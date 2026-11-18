//! The SQL of password history (kn-dev spec p5/04 C5): `identity.password_history`. Every statement
//! runs in the tenant's `TenantTx`; a user's entries are read and written under the user lock. No
//! route answers an entry, and a hash never leaves this module except as a `Secret`.

use kn_config::Secret;
use kn_db::TenantTx;
use sqlx::Row;
use uuid::Uuid;

use super::UserLock;

/// One earlier password of a user: its hash, as it was stored.
pub struct Entry {
    /// The row (UUIDv7: newer rows sort later).
    pub id: Uuid,
    /// The replaced hash (`{argon2}…` or a bcrypt hash).
    pub hash: Secret<String>,
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Entry").field("id", &self.id).finish_non_exhaustive()
    }
}

/// The newest `limit` entries of the locked user, newest first.
pub async fn newest(tx: &mut TenantTx<'_>, lock: &UserLock, limit: u32) -> Result<Vec<Entry>, sqlx::Error> {
    lock.check(tx)?;
    if limit == 0 {
        return Ok(Vec::new());
    }
    let rows = sqlx::query(
        "SELECT id, password_hash FROM identity.password_history WHERE tenant_id = $1 AND user_id = $2 \
         ORDER BY replaced_at DESC, id DESC LIMIT $3",
    )
    .bind(tx.tenant().as_uuid())
    .bind(lock.user())
    .bind(i64::from(limit))
    .fetch_all(tx.conn())
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(Entry {
                id: row.try_get("id")?,
                hash: Secret::new(row.try_get("password_hash")?),
            })
        })
        .collect()
}

/// The id of the locked user's newest entry: the set's guard that no replace committed while it
/// verified (C6).
pub async fn newest_id(tx: &mut TenantTx<'_>, lock: &UserLock) -> Result<Option<Uuid>, sqlx::Error> {
    lock.check(tx)?;
    sqlx::query_scalar(
        "SELECT id FROM identity.password_history WHERE tenant_id = $1 AND user_id = $2 \
         ORDER BY replaced_at DESC, id DESC LIMIT 1",
    )
    .bind(tx.tenant().as_uuid())
    .bind(lock.user())
    .fetch_optional(tx.conn())
    .await
}

/// Inserts `replaced` as the locked user's newest entry (`replaced_at = now()`).
pub async fn insert(tx: &mut TenantTx<'_>, lock: &UserLock, replaced: &Secret<String>) -> Result<(), sqlx::Error> {
    lock.check(tx)?;
    sqlx::query(
        "INSERT INTO identity.password_history (id, tenant_id, user_id, password_hash, replaced_at) \
         VALUES ($1, $2, $3, $4, now())",
    )
    .bind(Uuid::now_v7())
    .bind(tx.tenant().as_uuid())
    .bind(lock.user())
    .bind(replaced.expose())
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Deletes the locked user's entries beyond the newest `depth - 1` (all of them at depth 1).
pub async fn prune(tx: &mut TenantTx<'_>, lock: &UserLock, depth: u32) -> Result<u64, sqlx::Error> {
    lock.check(tx)?;
    let done = sqlx::query(
        "DELETE FROM identity.password_history h WHERE h.tenant_id = $1 AND h.user_id = $2 AND h.id NOT IN \
         (SELECT k.id FROM identity.password_history k WHERE k.tenant_id = $1 AND k.user_id = $2 \
          ORDER BY k.replaced_at DESC, k.id DESC LIMIT $3)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(lock.user())
    .bind(i64::from(depth.saturating_sub(1)))
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected())
}

/// Deletes every entry of the transaction's tenant beyond each user's newest `depth - 1`: the
/// prune a lowered `identity.password.history-depth` enqueues (C5). It takes no user lock: it only
/// deletes rows no check reads at the new depth, so a concurrent set loses nothing it needs.
pub async fn prune_tenant(tx: &mut TenantTx<'_>, depth: u32) -> Result<u64, sqlx::Error> {
    let done = sqlx::query(
        "DELETE FROM identity.password_history h USING \
         (SELECT id, row_number() OVER (PARTITION BY user_id ORDER BY replaced_at DESC, id DESC) AS n \
          FROM identity.password_history WHERE tenant_id = $1) ranked \
         WHERE h.tenant_id = $1 AND h.id = ranked.id AND ranked.n > $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(i64::from(depth.saturating_sub(1)))
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected())
}
