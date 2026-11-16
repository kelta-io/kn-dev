//! The approvals engine's own reads of its tables (kn-dev spec p3/11 C4, C7, C11): each in the
//! write's transaction, under the tenant's row-level security. Rows are written through the
//! pipeline only; nothing here writes.

use core_metadata::WriteError;
use core_metadata::store::Tx;
use serde_json::Value;
use uuid::Uuid;

/// The transaction's tenant.
fn tenant_of(tx: &Tx<'_, '_>) -> Result<Uuid, WriteError> {
    tx.tenant()
        .map(|tenant| tenant.as_uuid())
        .ok_or_else(|| WriteError::Internal("approvals are a tenant's rows".into()))
}

/// Runs `$query` (a built sqlx query) on the transaction's executor with `$fetch`.
macro_rules! run {
    ($tx:expr, $query:expr, $fetch:ident) => {
        match $tx {
            Tx::Tenant(t) => $query.$fetch(t.conn()).await,
            Tx::PlatformFor(t, _) | Tx::Platform(t) => $query.$fetch(t.conn()).await,
        }
    };
}

fn failed(what: &'static str) -> impl Fn(sqlx::Error) -> WriteError {
    move |e| WriteError::Internal(format!("approvals {what}: {e}"))
}

/// The pending request on record `record` of `collection` and its editability (C11): the probe of
/// the unique partial index `approval_request_pending`.
pub async fn pending_on(
    tx: &mut Tx<'_, '_>,
    collection: &str,
    record: Uuid,
) -> Result<Option<(Uuid, String)>, WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query_as(
        "SELECT id, record_editability FROM approval_request \
         WHERE tenant_id = $1 AND collection_name = $2 AND record_id = $3 AND status = 'PENDING'",
    )
    .bind(tenant)
    .bind(collection)
    .bind(record);
    run!(tx, query, fetch_optional).map_err(failed("pending request"))
}

/// The pending assignments of request `request`, by step then creation.
pub async fn pending_assignments(tx: &mut Tx<'_, '_>, request: Uuid) -> Result<Vec<Uuid>, WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query_scalar(
        "SELECT id FROM approval_assignment WHERE tenant_id = $1 AND request_id = $2 AND status = 'PENDING' \
         ORDER BY step_index, created_at, id",
    )
    .bind(tenant)
    .bind(request);
    run!(tx, query, fetch_all).map_err(failed("pending assignments"))
}

/// The statuses of step `step_index`'s assignments of request `request`.
pub async fn step_statuses(tx: &mut Tx<'_, '_>, request: Uuid, step_index: i64) -> Result<Vec<String>, WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query_scalar(
        "SELECT status FROM approval_assignment WHERE tenant_id = $1 AND request_id = $2 AND step_index = $3",
    )
    .bind(tenant)
    .bind(request)
    .bind(step_index);
    run!(tx, query, fetch_all).map_err(failed("step assignments"))
}

/// How many requests of process `process` are pending (C4).
pub async fn pending_of_process(tx: &mut Tx<'_, '_>, process: Uuid) -> Result<i64, WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query_scalar(
        "SELECT count(*) FROM approval_request WHERE tenant_id = $1 AND process_id = $2 AND status = 'PENDING'",
    )
    .bind(tenant)
    .bind(process);
    run!(tx, query, fetch_one).map_err(failed("process requests"))
}

/// The pins of the pending requests on records of `collection` (C4).
pub async fn pending_pins(tx: &mut Tx<'_, '_>, collection: &str) -> Result<Vec<Value>, WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query_scalar(
        "SELECT pinned FROM approval_request WHERE tenant_id = $1 AND collection_name = $2 AND status = 'PENDING'",
    )
    .bind(tenant)
    .bind(collection);
    run!(tx, query, fetch_all).map_err(failed("pending pins"))
}
