//! The idempotency key row of an atomic request (kn-dev spec p10/02 R16-R19), in the request's own
//! transaction: inserted first, completed before the commit. A committed request leaves one
//! complete row; a rolled-back one leaves none, so a retry runs from the start.

use axum::http::StatusCode;
use axum::response::Response;
use kn_db::TenantTx;
use serde_json::{Value, json};
use sqlx::Row;
use uuid::Uuid;

use crate::error::Context;

/// A key to claim.
#[derive(Debug)]
pub struct Key<'a> {
    /// The tenant.
    pub tenant: Uuid,
    /// The calling principal (R16).
    pub principal: &'a str,
    /// The `Idempotency-Key` header.
    pub key: &'a str,
    /// The request digest (R18).
    pub digest: &'a str,
    /// This request's id, stored for a replay's `meta`.
    pub request_id: &'a str,
    /// `atomic.idempotency-ttl-hours` (R19).
    pub ttl_hours: u64,
}

/// What claiming a key found.
#[derive(Debug)]
pub enum Claim {
    /// The key is new: the id of its row, to complete.
    Fresh(Uuid),
    /// The same request already committed: its stored answer (R17).
    Replay(Stored),
    /// The key belongs to a request with another body (R18).
    Reused,
}

/// A committed request's answer.
#[derive(Debug)]
pub struct Stored {
    status: u16,
    response: Value,
    request_id: String,
    compact: bool,
}

impl Stored {
    /// The answer of a replay: the stored status and document, `meta.replayed` and the first
    /// request's `requestId` (R17); `meta.replayedCompact` when only the ids were kept (R19).
    pub fn respond(self, ctx: &Context) -> Response {
        let mut document = self.response;
        if let Some(meta) = document.get_mut("meta").and_then(Value::as_object_mut) {
            meta.insert("replayed".into(), json!(true));
            meta.insert("requestId".into(), json!(self.request_id));
            if self.compact {
                meta.insert("replayedCompact".into(), json!(true));
            }
        }
        ctx.document(StatusCode::from_u16(self.status).unwrap_or(StatusCode::OK), &document)
    }
}

/// Claims `key` in `tx` (R17): a row older than the window is deleted first, then the insert wins
/// or the stored row decides. A concurrent request with the same key blocks on the insert until the
/// first commits or rolls back.
///
/// # Errors
/// A database failure.
pub async fn claim(tx: &mut TenantTx<'_>, key: Key<'_>) -> Result<Claim, sqlx::Error> {
    let hours = i64::try_from(key.ttl_hours).unwrap_or(i64::MAX / 2);
    sqlx::query(
        "DELETE FROM idempotency_key WHERE tenant_id = $1 AND principal = $2 AND key = $3 \
         AND created_at < now() - make_interval(hours => $4::int)",
    )
    .bind(key.tenant)
    .bind(key.principal)
    .bind(key.key)
    .bind(i32::try_from(hours).unwrap_or(i32::MAX))
    .execute(tx.conn())
    .await?;
    let id = Uuid::now_v7();
    let inserted = sqlx::query(
        "INSERT INTO idempotency_key (id, tenant_id, principal, key, request_digest, request_id) \
         VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (tenant_id, principal, key) DO NOTHING RETURNING id",
    )
    .bind(id)
    .bind(key.tenant)
    .bind(key.principal)
    .bind(key.key)
    .bind(key.digest)
    .bind(key.request_id)
    .fetch_optional(tx.conn())
    .await?;
    if inserted.is_some() {
        return Ok(Claim::Fresh(id));
    }
    let row = sqlx::query(
        "SELECT request_digest, status, response, compact, request_id FROM idempotency_key \
         WHERE tenant_id = $1 AND principal = $2 AND key = $3",
    )
    .bind(key.tenant)
    .bind(key.principal)
    .bind(key.key)
    .fetch_one(tx.conn())
    .await?;
    let digest: String = row.try_get("request_digest")?;
    if digest != key.digest {
        return Ok(Claim::Reused);
    }
    let status: Option<i32> = row.try_get("status")?;
    let response: Option<Value> = row.try_get("response")?;
    match (status, response) {
        (Some(status), Some(response)) => Ok(Claim::Replay(Stored {
            status: u16::try_from(status).unwrap_or(200),
            response,
            request_id: row.try_get("request_id")?,
            compact: row.try_get("compact")?,
        })),
        // A row that never completed cannot be committed (it is written in one transaction).
        _ => Ok(Claim::Fresh(id)),
    }
}

/// Stores the answer on the claimed row (R17), before the commit.
///
/// # Errors
/// A database failure.
pub async fn complete(
    tx: &mut TenantTx<'_>,
    tenant: Uuid,
    id: Uuid,
    status: i32,
    response: &Value,
    compact: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE idempotency_key SET status = $3, response = $4, compact = $5 WHERE tenant_id = $1 AND id = $2")
        .bind(tenant)
        .bind(id)
        .bind(status)
        .bind(response)
        .bind(compact)
        .execute(tx.conn())
        .await?;
    Ok(())
}
