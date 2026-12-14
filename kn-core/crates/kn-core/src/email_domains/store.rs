//! The only Rust that names `org_node_email_domain` and `org_node_email_domain_check` outside the
//! record pipeline's generic SQL: every server-written column (R9, R10), always in the tenant's own
//! `TenantTx`. Each statement names its tenant (`tenant_id = $1`) beside row-level security.

use core_tenancy::domains::proof::{LapseReason, Outcome, Row as Clock, Status};
use jiff::Timestamp;
use kn_db::TenantTx;
use uuid::Uuid;

pub(crate) use crate::domains::store::{at, us};

/// The columns of [`Row`].
macro_rules! columns {
    () => {
        "id, domain, org_node_id, sign_in_method, status, token, record_name, lapsed_reason, \
         (EXTRACT(EPOCH FROM created_at) * 1000000)::bigint AS created_us, \
         (EXTRACT(EPOCH FROM status_changed_at) * 1000000)::bigint AS status_changed_us, \
         (EXTRACT(EPOCH FROM last_checked_at) * 1000000)::bigint AS last_checked_us, \
         (EXTRACT(EPOCH FROM proof_missing_since) * 1000000)::bigint AS proof_missing_us"
    };
}

/// One email domain row as the hooks, the check and the job read it.
#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub(crate) struct Row {
    /// The row.
    pub id: Uuid,
    /// The domain (R2).
    pub domain: String,
    /// The node it belongs to.
    pub org_node_id: Uuid,
    /// The method R21 discovers, by name.
    pub sign_in_method: Option<String>,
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
}

impl Row {
    /// The row's status; an unknown one reads as `PENDING`.
    pub(crate) fn status(&self) -> Status {
        Status::parse(&self.status).unwrap_or(Status::Pending)
    }

    /// What the state machine reads (p9/10 R13, R14).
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
            " FROM org_node_email_domain WHERE tenant_id = $1 AND id = $2 FOR UPDATE"
        )
    } else {
        concat!(
            "SELECT ",
            columns!(),
            " FROM org_node_email_domain WHERE tenant_id = $1 AND id = $2"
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
        " FROM org_node_email_domain WHERE tenant_id = $1 AND id = ANY($2)"
    );
    sqlx::query_as(sql).bind(tenant).bind(ids).fetch_all(tx.conn()).await
}

/// Up to `limit` rows after `after`, by id: the job's walk (R9).
pub(crate) async fn page(tx: &mut TenantTx<'_>, after: Option<Uuid>, limit: i64) -> Result<Vec<Row>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let sql = concat!(
        "SELECT ",
        columns!(),
        " FROM org_node_email_domain WHERE tenant_id = $1 AND ($2::uuid IS NULL OR id > $2) ORDER BY id LIMIT $3"
    );
    sqlx::query_as(sql)
        .bind(tenant)
        .bind(after)
        .bind(limit)
        .fetch_all(tx.conn())
        .await
}

/// The tenant's row of `domain`, if any (R3's one row per domain).
pub(crate) async fn by_domain(tx: &mut TenantTx<'_>, domain: &str) -> Result<Option<Uuid>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query_scalar("SELECT id FROM org_node_email_domain WHERE tenant_id = $1 AND domain = $2")
        .bind(tenant)
        .bind(domain)
        .fetch_optional(tx.conn())
        .await
}

/// R9's throttle: stamps an API check now unless one ran within `seconds`; `Err(wait)` with the
/// seconds left otherwise.
pub(crate) async fn throttle(tx: &mut TenantTx<'_>, id: Uuid, seconds: i64) -> Result<Result<(), u32>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let left: Option<f64> = sqlx::query_scalar(
        "SELECT EXTRACT(EPOCH FROM (last_api_check_at + make_interval(secs => $3::float8) - now()))::float8 \
         FROM org_node_email_domain WHERE tenant_id = $1 AND id = $2 AND last_api_check_at IS NOT NULL \
         AND last_api_check_at > now() - make_interval(secs => $3::float8)",
    )
    .bind(tenant)
    .bind(id)
    .bind(seconds as f64)
    .fetch_optional(tx.conn())
    .await?;
    if let Some(left) = left {
        let wait = left.ceil().clamp(1.0, f64::from(u32::MAX));
        return Ok(Err(wait as u32));
    }
    sqlx::query("UPDATE org_node_email_domain SET last_api_check_at = now() WHERE tenant_id = $1 AND id = $2")
        .bind(tenant)
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(Ok(()))
}

/// The check's columns after one check.
pub(crate) async fn checked(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    outcome: Outcome,
    now: Timestamp,
    proof_missing_since: Option<Timestamp>,
) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "UPDATE org_node_email_domain SET last_checked_at = to_timestamp($3::float8 / 1000000), \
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

/// The row is `ACTIVE` (R10); `false` when it already was.
pub(crate) async fn activate(tx: &mut TenantTx<'_>, id: Uuid) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "UPDATE org_node_email_domain SET status = 'ACTIVE', lapsed_reason = NULL, proof_missing_since = NULL, \
         status_changed_at = now(), updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND status <> 'ACTIVE'",
    )
    .bind(tenant)
    .bind(id)
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() > 0)
}

/// The row is `LAPSED` with `reason` (R10); `false` when it already was.
pub(crate) async fn lapse(tx: &mut TenantTx<'_>, id: Uuid, reason: LapseReason) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "UPDATE org_node_email_domain SET status = 'LAPSED', lapsed_reason = $3, proof_missing_since = NULL, \
         status_changed_at = now(), updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND status <> 'LAPSED'",
    )
    .bind(tenant)
    .bind(id)
    .bind(reason.as_str())
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Deletes the row (its checks go with it); `false` when it was gone.
pub(crate) async fn delete(tx: &mut TenantTx<'_>, id: Uuid) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query("DELETE FROM org_node_email_domain WHERE tenant_id = $1 AND id = $2")
        .bind(tenant)
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected() > 0)
}

/// One `org-node-email-domain-checks` row (R9).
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

/// One check row (R9), then the domain's oldest past `keep`.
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
        "INSERT INTO org_node_email_domain_check (id, tenant_id, domain_id, result, checked_at, record_name, \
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
        "DELETE FROM org_node_email_domain_check WHERE tenant_id = $1 AND domain_id = $2 AND id NOT IN \
         (SELECT id FROM org_node_email_domain_check WHERE tenant_id = $1 AND domain_id = $2 \
          ORDER BY checked_at DESC, id DESC LIMIT $3)",
    )
    .bind(tenant)
    .bind(domain)
    .bind(keep)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// The ids of the email domains naming `node` or `method` (exactly one is set), at most `limit`,
/// and their count: R7's node guard and R23's method guard.
async fn naming(
    tx: &mut TenantTx<'_>,
    node: Option<Uuid>,
    method: Option<&str>,
    limit: i64,
) -> Result<(Vec<Uuid>, i64), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM org_node_email_domain WHERE tenant_id = $1 \
         AND ($2::uuid IS NULL OR org_node_id = $2) AND ($3::text IS NULL OR sign_in_method = $3)",
    )
    .bind(tenant)
    .bind(node)
    .bind(method)
    .fetch_one(tx.conn())
    .await?;
    if count == 0 {
        return Ok((Vec::new(), 0));
    }
    let ids = sqlx::query_scalar(
        "SELECT id FROM org_node_email_domain WHERE tenant_id = $1 \
         AND ($2::uuid IS NULL OR org_node_id = $2) AND ($3::text IS NULL OR sign_in_method = $3) \
         ORDER BY id LIMIT $4",
    )
    .bind(tenant)
    .bind(node)
    .bind(method)
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    Ok((ids, count))
}

/// The ids of the email domains naming `node`, at most `limit`, and their count (R7).
pub(crate) async fn on_node(tx: &mut TenantTx<'_>, node: Uuid, limit: i64) -> Result<(Vec<Uuid>, i64), sqlx::Error> {
    naming(tx, Some(node), None, limit).await
}

/// The ids of the email domains whose `signInMethod` is `method`, at most `limit`, and their
/// count (R23).
pub(crate) async fn naming_method(
    tx: &mut TenantTx<'_>,
    method: &str,
    limit: i64,
) -> Result<(Vec<Uuid>, i64), sqlx::Error> {
    naming(tx, None, Some(method), limit).await
}

/// R12: the names of the providers (`providers`) or methods bound to `node`, at most `limit`, and
/// their count.
pub(crate) async fn bound_to_node(
    tx: &mut TenantTx<'_>,
    providers: bool,
    node: Uuid,
    limit: i64,
) -> Result<(Vec<String>, i64), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let (count, names) = if providers {
        (
            "SELECT count(*) FROM oidc_provider WHERE tenant_id = $1 AND org_node_id = $2",
            "SELECT name FROM oidc_provider WHERE tenant_id = $1 AND org_node_id = $2 ORDER BY name LIMIT $3",
        )
    } else {
        (
            "SELECT count(*) FROM auth_method WHERE tenant_id = $1 AND org_node_id = $2",
            "SELECT name FROM auth_method WHERE tenant_id = $1 AND org_node_id = $2 ORDER BY name LIMIT $3",
        )
    };
    let total: i64 = sqlx::query_scalar(count)
        .bind(tenant)
        .bind(node)
        .fetch_one(tx.conn())
        .await?;
    if total == 0 {
        return Ok((Vec::new(), 0));
    }
    let found = sqlx::query_scalar(names)
        .bind(tenant)
        .bind(node)
        .bind(limit)
        .fetch_all(tx.conn())
        .await?;
    Ok((found, total))
}

/// R33: a decommission removes, in this order, every email domain of the tenant (checks with
/// them), its node setting values, its node-bound methods and its node-bound providers, so no
/// `RESTRICT` reference into its nodes is left. Returns the rows each statement removed.
pub(crate) async fn decommission(tx: &mut TenantTx<'_>) -> Result<[u64; 4], sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let mut removed = [0_u64; 4];
    for (i, sql) in [
        "DELETE FROM org_node_email_domain WHERE tenant_id = $1",
        "DELETE FROM setting_value WHERE tenant_id = $1 AND org_node_id IS NOT NULL",
        "DELETE FROM auth_method WHERE tenant_id = $1 AND org_node_id IS NOT NULL",
        "DELETE FROM oidc_provider WHERE tenant_id = $1 AND org_node_id IS NOT NULL",
    ]
    .into_iter()
    .enumerate()
    {
        removed[i] = sqlx::query(sql).bind(tenant).execute(tx.conn()).await?.rows_affected();
    }
    Ok(removed)
}

/// A method's kind and node, by name (R23); `None` when the tenant has no such method.
pub(crate) async fn method(tx: &mut TenantTx<'_>, name: &str) -> Result<Option<(String, Option<Uuid>)>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query_as("SELECT kind, org_node_id FROM auth_method WHERE tenant_id = $1 AND name = $2")
        .bind(tenant)
        .bind(name)
        .fetch_optional(tx.conn())
        .await
}

/// Whether `ancestor` is `node` or one of its ancestors (01's closure).
pub(crate) async fn at_or_above(tx: &mut TenantTx<'_>, ancestor: Uuid, node: Uuid) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM org_node_closure \
         WHERE tenant_id = $1 AND ancestor_id = $2 AND descendant_id = $3)",
    )
    .bind(tenant)
    .bind(ancestor)
    .bind(node)
    .fetch_one(tx.conn())
    .await
}
