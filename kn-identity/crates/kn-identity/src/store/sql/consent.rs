//! The SQL of consents (kn-dev spec p5/09 C10): `identity.app_consent`. Every statement runs in the
//! tenant's `TenantTx` and names its tenant. An upsert and a withdrawal take the user lock (C10);
//! the bulk deletes of the reconcile and the user rule do not (a delete only ends access, and the
//! token endpoint's re-check refuses what a racing approval leaves, C9).

use jiff::Timestamp;
use kn_db::TenantTx;
use sqlx::Row;
use uuid::Uuid;

use super::{UserLock, ts};

/// One consent row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Consent {
    /// The row.
    pub id: Uuid,
    /// The user who approved.
    pub user_id: Uuid,
    /// The app's `client_id`.
    pub client_id: String,
    /// The approved scopes.
    pub scopes: Vec<String>,
    /// The approved resource URIs (kn-dev spec p8/07 C12).
    pub resources: Vec<String>,
    /// A URL client's `client_name` at the last approval (kn-dev spec p8/07 C12).
    pub client_name: Option<String>,
    /// The first approval.
    pub granted_at: Timestamp,
    /// The last approval that changed or confirmed it.
    pub updated_at: Timestamp,
}

/// The columns every read selects (a literal: the SQL lint takes no built string).
macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT id, user_id, client_id, scopes, resources, client_name, \
             (extract(epoch FROM created_at) * 1000000)::bigint AS granted_us, \
             (extract(epoch FROM updated_at) * 1000000)::bigint AS updated_us \
             FROM identity.app_consent ",
            $rest
        )
    };
}

fn consent(row: &sqlx::postgres::PgRow) -> Result<Consent, sqlx::Error> {
    Ok(Consent {
        id: row.try_get("id")?,
        user_id: row.try_get("user_id")?,
        client_id: row.try_get("client_id")?,
        scopes: row.try_get("scopes")?,
        resources: row.try_get("resources")?,
        client_name: row.try_get("client_name")?,
        granted_at: ts(row.try_get("granted_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
        updated_at: ts(row.try_get("updated_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
    })
}

/// `user`'s consent for `client_id`, if any (the step's read, C3; the token endpoint's, C9).
pub async fn of(tx: &mut TenantTx<'_>, user: Uuid, client_id: &str) -> Result<Option<Consent>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(select!("WHERE tenant_id = $1 AND user_id = $2 AND client_id = $3"))
        .bind(tenant)
        .bind(user)
        .bind(client_id)
        .fetch_optional(tx.conn())
        .await?;
    row.as_ref().map(consent).transpose()
}

/// One consent by id (the routes: another tenant's is not found, RLS and the predicate).
pub async fn by_id(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Consent>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(select!("WHERE tenant_id = $1 AND id = $2"))
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    row.as_ref().map(consent).transpose()
}

/// Up to `limit` of `user`'s consents, newest first (`updated_at DESC, id DESC`), after the keyset
/// `after` (C11).
pub async fn page_of(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    after: Option<(Timestamp, Uuid)>,
    limit: i64,
) -> Result<Vec<Consent>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = match after {
        None => {
            sqlx::query(select!(
                "WHERE tenant_id = $1 AND user_id = $2 ORDER BY updated_at DESC, id DESC LIMIT $3"
            ))
            .bind(tenant)
            .bind(user)
            .bind(limit)
            .fetch_all(tx.conn())
            .await?
        }
        Some((at, id)) => {
            sqlx::query(select!(
                "WHERE tenant_id = $1 AND user_id = $2 \
                 AND (updated_at, id) < (to_timestamp($4::double precision / 1000000), $5) \
                 ORDER BY updated_at DESC, id DESC LIMIT $3"
            ))
            .bind(tenant)
            .bind(user)
            .bind(limit)
            .bind(super::micros_f64(at))
            .bind(id)
            .fetch_all(tx.conn())
            .await?
        }
    };
    rows.iter().map(consent).collect()
}

/// What one approval adds (C8; kn-dev spec p8/07 C12).
#[derive(Clone, Copy, Debug)]
pub struct Approval<'a> {
    /// The approved scopes.
    pub scopes: &'a [String],
    /// The approved resource URIs.
    pub resources: &'a [String],
    /// A URL client's `client_name`.
    pub client_name: Option<&'a str>,
}

/// The locked user's consent for `client_id` with the union of its scopes and resources and the
/// approval's (C8): the row after the write, the scopes and the resources this approval added.
pub async fn upsert(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    client_id: &str,
    approval: Approval<'_>,
) -> Result<(Consent, Vec<String>, Vec<String>), sqlx::Error> {
    lock.check(tx)?;
    let before = of(tx, lock.user(), client_id).await?;
    let union = |stored: Vec<String>, asked: &[String]| {
        let mut stored = stored;
        let mut added = Vec::new();
        for value in asked {
            if !stored.contains(value) {
                stored.push(value.clone());
                added.push(value.clone());
            }
        }
        (stored, added)
    };
    let (scopes, added) = union(
        before.as_ref().map(|c| c.scopes.clone()).unwrap_or_default(),
        approval.scopes,
    );
    let (resources, added_resources) = union(
        before.as_ref().map(|c| c.resources.clone()).unwrap_or_default(),
        approval.resources,
    );
    let client_name = approval
        .client_name
        .map(str::to_owned)
        .or_else(|| before.and_then(|c| c.client_name));
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(
        "INSERT INTO identity.app_consent (id, tenant_id, user_id, client_id, scopes, resources, client_name) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         ON CONFLICT (tenant_id, user_id, client_id) DO UPDATE SET scopes = EXCLUDED.scopes, \
         resources = EXCLUDED.resources, client_name = EXCLUDED.client_name, updated_at = now() \
         RETURNING id, user_id, client_id, scopes, resources, client_name, \
         (extract(epoch FROM created_at) * 1000000)::bigint AS granted_us, \
         (extract(epoch FROM updated_at) * 1000000)::bigint AS updated_us",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .bind(lock.user())
    .bind(client_id)
    .bind(&scopes)
    .bind(&resources)
    .bind(client_name.as_deref())
    .fetch_one(tx.conn())
    .await?;
    Ok((consent(&row)?, added, added_resources))
}

/// Deletes the locked user's consent `id` (C12): the row deleted, or none.
pub async fn delete(tx: &mut TenantTx<'_>, lock: &UserLock, id: Uuid) -> Result<Option<Consent>, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(
        "DELETE FROM identity.app_consent WHERE tenant_id = $1 AND user_id = $2 AND id = $3 \
         RETURNING id, user_id, client_id, scopes, resources, client_name, \
         (extract(epoch FROM created_at) * 1000000)::bigint AS granted_us, \
         (extract(epoch FROM updated_at) * 1000000)::bigint AS updated_us",
    )
    .bind(tenant)
    .bind(lock.user())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(consent).transpose()
}

/// Deletes up to `limit` consents of clients not in `keep` (the reconcile, C12: apps deleted or
/// set inactive). A URL client's consent (`https://…`, kn-dev spec p8/07 C12) is not an app's and
/// is kept. Answers how many it deleted.
pub async fn delete_not_in(tx: &mut TenantTx<'_>, keep: &[String], limit: i64) -> Result<u64, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "DELETE FROM identity.app_consent WHERE tenant_id = $1 AND id IN \
         (SELECT id FROM identity.app_consent WHERE tenant_id = $1 AND NOT (client_id = ANY($2)) \
         AND left(client_id, 8) <> 'https://' LIMIT $3)",
    )
    .bind(tenant)
    .bind(keep)
    .bind(limit)
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected())
}

/// Deletes every consent of `user` (the user rule, C12: a user who is gone).
pub async fn delete_of_user(tx: &mut TenantTx<'_>, user: Uuid) -> Result<u64, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query("DELETE FROM identity.app_consent WHERE tenant_id = $1 AND user_id = $2")
        .bind(tenant)
        .bind(user)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected())
}
