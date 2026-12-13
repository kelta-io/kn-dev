//! The only Rust that names `org_node_domain` and `org_node_domain_check` outside the record
//! pipeline's generic SQL: every server-written column (R9–R14), in the tenant's own `TenantTx`.
//! Each statement names its tenant (`tenant_id = $1`) beside row-level security.

use core_tenancy::domains::proof::{LapseReason, Outcome, Row as Clock, Status};
use jiff::Timestamp;
use kn_db::TenantTx;
use uuid::Uuid;

/// The columns of [`Row`].
macro_rules! columns {
    () => {
        "id, host, org_node_id, status, token, record_name, lapsed_reason, \
         (EXTRACT(EPOCH FROM created_at) * 1000000)::bigint AS created_us, \
         (EXTRACT(EPOCH FROM status_changed_at) * 1000000)::bigint AS status_changed_us, \
         (EXTRACT(EPOCH FROM last_checked_at) * 1000000)::bigint AS last_checked_us, \
         (EXTRACT(EPOCH FROM proof_missing_since) * 1000000)::bigint AS proof_missing_us, \
         certificate_status, \
         (EXTRACT(EPOCH FROM certificate_not_after) * 1000000)::bigint AS certificate_not_after_us, \
         certificate_error_type, certificate_error_detail"
    };
}

/// One domain row as the hooks, the check and the job read it.
#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub(crate) struct Row {
    /// The row.
    pub id: Uuid,
    /// The host (R1).
    pub host: String,
    /// The node it routes to.
    pub org_node_id: Uuid,
    /// `PENDING`, `ACTIVE` or `LAPSED`.
    pub status: String,
    /// The proof's token (R9).
    pub token: String,
    /// The proof's record name (R9).
    pub record_name: String,
    /// Why it lapsed.
    pub lapsed_reason: Option<String>,
    /// Micros.
    pub created_us: i64,
    /// Micros.
    pub status_changed_us: i64,
    /// Micros.
    pub last_checked_us: Option<i64>,
    /// Micros.
    pub proof_missing_us: Option<i64>,
    /// `NONE`, `PENDING`, `ISSUED` or `FAILED` (R15).
    pub certificate_status: String,
    /// Micros.
    pub certificate_not_after_us: Option<i64>,
    /// The last ACME problem type.
    pub certificate_error_type: Option<String>,
    /// The last ACME problem detail.
    pub certificate_error_detail: Option<String>,
}

/// A timestamp from micros.
pub(crate) fn at(us: i64) -> Timestamp {
    Timestamp::from_microsecond(us).unwrap_or(Timestamp::UNIX_EPOCH)
}

/// Micros of a timestamp.
pub(crate) fn us(at: Timestamp) -> i64 {
    at.as_microsecond()
}

impl Row {
    /// The row's status; an unknown one reads as `PENDING`.
    pub(crate) fn status(&self) -> Status {
        Status::parse(&self.status).unwrap_or(Status::Pending)
    }

    /// What the state machine reads (R13, R14).
    pub(crate) fn clock(&self) -> Clock {
        Clock {
            status: self.status(),
            created_at: at(self.created_us),
            status_changed_at: at(self.status_changed_us),
            last_checked_at: self.last_checked_us.map(at),
            proof_missing_since: self.proof_missing_us.map(at),
        }
    }
}

/// The row `id`, locked when `lock`.
pub(crate) async fn get(tx: &mut TenantTx<'_>, id: Uuid, lock: bool) -> Result<Option<Row>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let sql = if lock {
        concat!(
            "SELECT ",
            columns!(),
            " FROM org_node_domain WHERE tenant_id = $1 AND id = $2 FOR UPDATE"
        )
    } else {
        concat!(
            "SELECT ",
            columns!(),
            " FROM org_node_domain WHERE tenant_id = $1 AND id = $2"
        )
    };
    sqlx::query_as(sql)
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await
}

/// Several rows by id, for the computed attributes.
pub(crate) async fn many(tx: &mut TenantTx<'_>, ids: &[Uuid]) -> Result<Vec<Row>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let sql = concat!(
        "SELECT ",
        columns!(),
        " FROM org_node_domain WHERE tenant_id = $1 AND id = ANY($2)"
    );
    sqlx::query_as(sql).bind(tenant).bind(ids).fetch_all(tx.conn()).await
}

/// Up to `limit` rows after `after`, by id: the job's walk (R13, R14).
pub(crate) async fn page(tx: &mut TenantTx<'_>, after: Option<Uuid>, limit: i64) -> Result<Vec<Row>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let sql = concat!(
        "SELECT ",
        columns!(),
        " FROM org_node_domain WHERE tenant_id = $1 AND ($2::uuid IS NULL OR id > $2) ORDER BY id LIMIT $3"
    );
    sqlx::query_as(sql)
        .bind(tenant)
        .bind(after)
        .bind(limit)
        .fetch_all(tx.conn())
        .await
}

/// The tenant's row of `host`, if any (R3's one row per host).
pub(crate) async fn by_host(tx: &mut TenantTx<'_>, host: &str) -> Result<Option<Uuid>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query_scalar("SELECT id FROM org_node_domain WHERE tenant_id = $1 AND host = $2")
        .bind(tenant)
        .bind(host)
        .fetch_optional(tx.conn())
        .await
}

/// R11's throttle: stamps an API check now unless one ran within `seconds`; `Err(wait)` with
/// the seconds left otherwise.
pub(crate) async fn throttle(tx: &mut TenantTx<'_>, id: Uuid, seconds: i64) -> Result<Result<(), u32>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let left: Option<f64> = sqlx::query_scalar(
        "SELECT EXTRACT(EPOCH FROM (last_api_check_at + make_interval(secs => $3::float8) - now()))::float8 \
         FROM org_node_domain WHERE tenant_id = $1 AND id = $2 AND last_api_check_at IS NOT NULL \
         AND last_api_check_at > now() - make_interval(secs => $3::float8)",
    )
    .bind(tenant)
    .bind(id)
    .bind(seconds as f64)
    .fetch_optional(tx.conn())
    .await?;
    if let Some(left) = left {
        // Whole seconds, at least one (`Retry-After`).
        let wait = left.ceil().clamp(1.0, f64::from(u32::MAX));
        return Ok(Err(wait as u32));
    }
    sqlx::query("UPDATE org_node_domain SET last_api_check_at = now() WHERE tenant_id = $1 AND id = $2")
        .bind(tenant)
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(Ok(()))
}

/// The check's columns after one check (R10, R14).
pub(crate) async fn checked(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    outcome: Outcome,
    now: Timestamp,
    proof_missing_since: Option<Timestamp>,
) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "UPDATE org_node_domain SET last_checked_at = to_timestamp($3::float8 / 1000000), \
         last_check_result = $4, \
         proof_missing_since = CASE WHEN $5::bigint IS NULL THEN NULL ELSE to_timestamp($5::float8 / 1000000) END, \
         updated_at = now() WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant)
    .bind(id)
    .bind(us(now))
    .bind(outcome.as_str())
    .bind(proof_missing_since.map(us))
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// The row is `ACTIVE` (R12); `false` when it already was.
pub(crate) async fn activate(tx: &mut TenantTx<'_>, id: Uuid) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "UPDATE org_node_domain SET status = 'ACTIVE', lapsed_reason = NULL, proof_missing_since = NULL, \
         status_changed_at = now(), updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND status <> 'ACTIVE'",
    )
    .bind(tenant)
    .bind(id)
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() > 0)
}

/// The row is `LAPSED` with `reason` (R12, R14); `false` when it already was.
pub(crate) async fn lapse(tx: &mut TenantTx<'_>, id: Uuid, reason: LapseReason) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "UPDATE org_node_domain SET status = 'LAPSED', lapsed_reason = $3, proof_missing_since = NULL, \
         certificate_status = 'NONE', certificate_not_after = NULL, certificate_error_type = NULL, \
         certificate_error_detail = NULL, status_changed_at = now(), updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND status <> 'LAPSED'",
    )
    .bind(tenant)
    .bind(id)
    .bind(reason.as_str())
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Deletes the row (its checks go with it, R6, R13, R14); `false` when it was gone.
pub(crate) async fn delete(tx: &mut TenantTx<'_>, id: Uuid) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query("DELETE FROM org_node_domain WHERE tenant_id = $1 AND id = $2")
        .bind(tenant)
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected() > 0)
}

/// One `org-node-domain-checks` row (R11).
pub(crate) struct CheckRow<'a> {
    /// The row's id.
    pub(crate) id: Uuid,
    /// The domain checked.
    pub(crate) domain: Uuid,
    /// What the check found.
    pub(crate) outcome: Outcome,
    /// When.
    pub(crate) at: Timestamp,
    /// The TXT record name asked.
    pub(crate) record_name: &'a str,
    /// The user who asked for it, if one did.
    pub(crate) by: Option<Uuid>,
}

/// One check row (R11), then the domain's oldest past `keep`.
pub(crate) async fn record_check(tx: &mut TenantTx<'_>, row: &CheckRow<'_>, keep: i64) -> Result<(), sqlx::Error> {
    let CheckRow {
        id: check,
        domain,
        outcome,
        at: now,
        record_name,
        by,
    } = *row;
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "INSERT INTO org_node_domain_check (id, tenant_id, domain_id, result, checked_at, record_name, \
         created_at, created_by, updated_at, updated_by) \
         VALUES ($1, $2, $3, $4, to_timestamp($5::float8 / 1000000), $6, now(), $7, now(), $7)",
    )
    .bind(check)
    .bind(tenant)
    .bind(domain)
    .bind(outcome.as_str())
    .bind(us(now))
    .bind(record_name)
    .bind(by)
    .execute(tx.conn())
    .await?;
    sqlx::query(
        "DELETE FROM org_node_domain_check WHERE tenant_id = $1 AND domain_id = $2 AND id NOT IN \
         (SELECT id FROM org_node_domain_check WHERE tenant_id = $1 AND domain_id = $2 \
          ORDER BY checked_at DESC, id DESC LIMIT $3)",
    )
    .bind(tenant)
    .bind(domain)
    .bind(keep)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// The ids of the domains naming `node`, at most `limit`, and their count (R7).
pub(crate) async fn on_node(tx: &mut TenantTx<'_>, node: Uuid, limit: i64) -> Result<(Vec<Uuid>, i64), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM org_node_domain WHERE tenant_id = $1 AND org_node_id = $2")
            .bind(tenant)
            .bind(node)
            .fetch_one(tx.conn())
            .await?;
    if count == 0 {
        return Ok((Vec::new(), 0));
    }
    let ids = sqlx::query_scalar(
        "SELECT id FROM org_node_domain WHERE tenant_id = $1 AND org_node_id = $2 ORDER BY id LIMIT $3",
    )
    .bind(tenant)
    .bind(node)
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    Ok((ids, count))
}

/// R37: every domain of the tenant goes (a decommission), checks with them.
pub(crate) async fn delete_all(tx: &mut TenantTx<'_>) -> Result<u64, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    Ok(sqlx::query("DELETE FROM org_node_domain WHERE tenant_id = $1")
        .bind(tenant)
        .execute(tx.conn())
        .await?
        .rows_affected())
}
