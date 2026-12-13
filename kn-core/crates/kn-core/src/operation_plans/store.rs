//! The only Rust that names `operation_plan` (R10): plain statements in the caller's `TenantTx`,
//! each carrying the tenant predicate. States move only forward: every transition is one `UPDATE`
//! guarded by the state it leaves, so of two racing requests one wins and the other changes
//! nothing.

use kn_db::TenantTx;
use serde_json::{Value, json};
use uuid::Uuid;

/// The columns a plan reads back with; `pending` past `expires_at` reads as `expired`.
macro_rules! columns {
    () => {
        "id, operation, method, path_template, parameters, body, basis_kind, basis_digest, note, \
         request_digest, \
         CASE WHEN state = 'pending' AND expires_at <= now() THEN 'expired' ELSE state END AS state, \
         requested_by, via, org_assignment_id, \
         to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at, \
         to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS expires_at, \
         to_char(COALESCE(decided_at, CASE WHEN state = 'pending' AND expires_at <= now() THEN expires_at END) \
                 AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS decided_at, \
         outcome_status, outcome_error_codes"
    };
}

/// The state a row reads as (`pending` past `expires_at` is `expired`).
macro_rules! effective_state {
    () => {
        "(CASE WHEN state = 'pending' AND expires_at <= now() THEN 'expired' ELSE state END)"
    };
}

/// One row as [`columns`] reads it.
#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    operation: String,
    method: String,
    path_template: String,
    parameters: Value,
    body: Option<Value>,
    basis_kind: Option<String>,
    basis_digest: Option<String>,
    note: String,
    request_digest: String,
    state: String,
    requested_by: Uuid,
    via: Option<Uuid>,
    org_assignment_id: Option<Uuid>,
    created_at: String,
    expires_at: String,
    decided_at: Option<String>,
    outcome_status: Option<i32>,
    outcome_error_codes: Option<Value>,
}

/// One plan as stored.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Plan {
    pub(crate) id: Uuid,
    pub(crate) operation: String,
    pub(crate) method: String,
    pub(crate) path_template: String,
    pub(crate) parameters: Value,
    pub(crate) body: Value,
    pub(crate) basis: Option<(String, String)>,
    pub(crate) note: String,
    pub(crate) request_digest: String,
    pub(crate) state: String,
    pub(crate) requested_by: Uuid,
    pub(crate) via: Option<Uuid>,
    /// The assignment of the request that drafted it (kn-dev spec p9/06 R33).
    pub(crate) org_assignment: Option<Uuid>,
    pub(crate) created_at: String,
    pub(crate) expires_at: String,
    pub(crate) decided_at: Option<String>,
    pub(crate) outcome: Option<(i32, Value)>,
}

impl Plan {
    fn of(row: Row) -> Self {
        Self {
            id: row.id,
            operation: row.operation,
            method: row.method,
            path_template: row.path_template,
            parameters: row.parameters,
            body: row.body.unwrap_or(Value::Null),
            basis: row.basis_kind.zip(row.basis_digest),
            note: row.note,
            request_digest: row.request_digest,
            state: row.state,
            requested_by: row.requested_by,
            via: row.via,
            org_assignment: row.org_assignment_id,
            created_at: row.created_at,
            expires_at: row.expires_at,
            decided_at: row.decided_at,
            outcome: row
                .outcome_status
                .map(|status| (status, row.outcome_error_codes.unwrap_or_else(|| json!([])))),
        }
    }

    /// The basis digest, when the plan has one.
    pub(crate) fn basis_digest(&self) -> Option<String> {
        self.basis.as_ref().map(|(_, digest)| digest.clone())
    }
}

/// A plan to insert.
#[derive(Clone, Debug)]
pub(crate) struct NewPlan<'a> {
    pub(crate) id: Uuid,
    pub(crate) operation: &'a str,
    pub(crate) method: &'a str,
    pub(crate) path_template: &'a str,
    pub(crate) parameters: &'a Value,
    pub(crate) body: &'a Value,
    pub(crate) basis: Option<(&'a str, &'a str)>,
    pub(crate) note: &'a str,
    pub(crate) request_digest: &'a str,
    pub(crate) requested_by: Uuid,
    pub(crate) via: Option<Uuid>,
    /// The drafting request's assignment (kn-dev spec p9/06 R33).
    pub(crate) org_assignment: Option<Uuid>,
    pub(crate) ttl_seconds: i64,
}

/// Inserts `plan` `pending`, expiring `ttl_seconds` from now; the stored row.
pub(crate) async fn insert(tx: &mut TenantTx<'_>, plan: &NewPlan<'_>) -> Result<Plan, sqlx::Error> {
    let body = (!plan.body.is_null()).then_some(plan.body);
    let row: Row = sqlx::query_as(concat!(
        "INSERT INTO operation_plan (tenant_id, id, operation, method, path_template, parameters, body, \
         basis_kind, basis_digest, note, request_digest, requested_by, via, expires_at, org_assignment_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, now() + $14::bigint * interval '1 second', $15) \
         RETURNING ",
        columns!()
    ))
    .bind(tx.tenant().as_uuid())
    .bind(plan.id)
    .bind(plan.operation)
    .bind(plan.method)
    .bind(plan.path_template)
    .bind(plan.parameters)
    .bind(body)
    .bind(plan.basis.map(|(kind, _)| kind))
    .bind(plan.basis.map(|(_, digest)| digest))
    .bind(plan.note)
    .bind(plan.request_digest)
    .bind(plan.requested_by)
    .bind(plan.via)
    .bind(plan.ttl_seconds)
    .bind(plan.org_assignment)
    .fetch_one(tx.conn())
    .await?;
    Ok(Plan::of(row))
}

/// How many plans `user` has pending and unexpired.
pub(crate) async fn pending_of(tx: &mut TenantTx<'_>, user: Uuid) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT count(*) FROM operation_plan \
         WHERE tenant_id = $1 AND requested_by = $2 AND state = 'pending' AND expires_at > now()",
    )
    .bind(tx.tenant().as_uuid())
    .bind(user)
    .fetch_one(tx.conn())
    .await
}

/// Serializes the pending count of `user` against a concurrent create (a transaction lock).
pub(crate) async fn lock_requester(tx: &mut TenantTx<'_>, user: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('operation_plan:' || $1::text || ':' || $2::text, 0))")
        .bind(tx.tenant().as_uuid())
        .bind(user)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// What a list reads.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Listing<'a> {
    /// Only this requester's plans; `None`: the tenant's.
    pub(crate) requester: Option<Uuid>,
    /// Only plans drafted at this assignment (kn-dev spec p9/06 R33: a binding below the root);
    /// `None`: any.
    pub(crate) assignment: Option<Uuid>,
    /// Only plans that read as this state.
    pub(crate) state: Option<&'a str>,
    pub(crate) limit: i64,
    pub(crate) offset: i64,
}

macro_rules! listed {
    () => {
        concat!(
            "tenant_id = $1 AND ($2::uuid IS NULL OR requested_by = $2) AND ($3::text IS NULL OR ",
            effective_state!(),
            " = $3) AND ($4::uuid IS NULL OR org_assignment_id = $4)"
        )
    };
}

/// The plans `listing` admits, newest first, and how many there are.
pub(crate) async fn page(tx: &mut TenantTx<'_>, listing: Listing<'_>) -> Result<(Vec<Plan>, i64), sqlx::Error> {
    let total: i64 = sqlx::query_scalar(concat!("SELECT count(*) FROM operation_plan WHERE ", listed!()))
        .bind(tx.tenant().as_uuid())
        .bind(listing.requester)
        .bind(listing.state)
        .bind(listing.assignment)
        .fetch_one(tx.conn())
        .await?;
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM operation_plan WHERE ",
        listed!(),
        " ORDER BY created_at DESC, id DESC LIMIT $5 OFFSET $6"
    ))
    .bind(tx.tenant().as_uuid())
    .bind(listing.requester)
    .bind(listing.state)
    .bind(listing.assignment)
    .bind(listing.limit)
    .bind(listing.offset)
    .fetch_all(tx.conn())
    .await?;
    Ok((rows.into_iter().map(Plan::of).collect(), total))
}

/// The plan `id`, `FOR UPDATE` when `lock`.
pub(crate) async fn get(tx: &mut TenantTx<'_>, id: Uuid, lock: bool) -> Result<Option<Plan>, sqlx::Error> {
    let sql = if lock {
        concat!(
            "SELECT ",
            columns!(),
            " FROM operation_plan WHERE tenant_id = $1 AND id = $2 FOR UPDATE"
        )
    } else {
        concat!(
            "SELECT ",
            columns!(),
            " FROM operation_plan WHERE tenant_id = $1 AND id = $2"
        )
    };
    let row: Option<Row> = sqlx::query_as(sql)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    Ok(row.map(Plan::of))
}

/// `pending` → `withdrawn` for its requester, while unexpired; the row, or `None` when nothing
/// moved.
pub(crate) async fn withdraw(tx: &mut TenantTx<'_>, id: Uuid, requester: Uuid) -> Result<Option<Plan>, sqlx::Error> {
    let row: Option<Row> = sqlx::query_as(concat!(
        "UPDATE operation_plan SET state = 'withdrawn', decided_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND requested_by = $3 AND state = 'pending' AND expires_at > now() \
         RETURNING ",
        columns!()
    ))
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(requester)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map(Plan::of))
}

/// `pending` → `reserved`, while unexpired; the row, or `None` when another request won.
pub(crate) async fn reserve(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Plan>, sqlx::Error> {
    let row: Option<Row> = sqlx::query_as(concat!(
        "UPDATE operation_plan SET state = 'reserved', reserved_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND state = 'pending' AND expires_at > now() \
         RETURNING ",
        columns!()
    ))
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map(Plan::of))
}

/// `reserved` → `state` (`applied` or `failed`) with the outcome; the row, or `None` when the plan
/// was not reserved.
pub(crate) async fn decide(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    state: &str,
    status: i32,
    error_codes: &Value,
) -> Result<Option<Plan>, sqlx::Error> {
    let row: Option<Row> = sqlx::query_as(concat!(
        "UPDATE operation_plan SET state = $3, decided_at = now(), outcome_status = $4, outcome_error_codes = $5 \
         WHERE tenant_id = $1 AND id = $2 AND state = 'reserved' AND $3 IN ('applied', 'failed') \
         RETURNING ",
        columns!()
    ))
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(state)
    .bind(status)
    .bind(error_codes)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map(Plan::of))
}

/// At most `limit` `pending` plans past `expires_at` → `expired`; the rows moved.
pub(crate) async fn expire(tx: &mut TenantTx<'_>, limit: i64) -> Result<Vec<Plan>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "UPDATE operation_plan SET state = 'expired', decided_at = expires_at \
         WHERE tenant_id = $1 AND state = 'pending' AND (tenant_id, id) IN ( \
           SELECT tenant_id, id FROM operation_plan \
           WHERE tenant_id = $1 AND state = 'pending' AND expires_at <= now() \
           ORDER BY expires_at LIMIT $2 FOR UPDATE SKIP LOCKED) \
         RETURNING ",
        columns!()
    ))
    .bind(tx.tenant().as_uuid())
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows.into_iter().map(Plan::of).collect())
}

/// At most `limit` `reserved` plans with no outcome for `seconds` → `unknown`; the rows moved.
pub(crate) async fn abandon(tx: &mut TenantTx<'_>, seconds: i64, limit: i64) -> Result<Vec<Plan>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "UPDATE operation_plan SET state = 'unknown', decided_at = now() \
         WHERE tenant_id = $1 AND state = 'reserved' AND (tenant_id, id) IN ( \
           SELECT tenant_id, id FROM operation_plan \
           WHERE tenant_id = $1 AND state = 'reserved' \
             AND reserved_at <= now() - $2::bigint * interval '1 second' \
           ORDER BY reserved_at LIMIT $3 FOR UPDATE SKIP LOCKED) \
         RETURNING ",
        columns!()
    ))
    .bind(tx.tenant().as_uuid())
    .bind(seconds)
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows.into_iter().map(Plan::of).collect())
}
