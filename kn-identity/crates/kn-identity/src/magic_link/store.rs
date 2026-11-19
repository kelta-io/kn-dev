//! The SQL of sign-in links (kn-dev spec p5/10 → Sign-in links): the request's throttle count, the
//! columns a magic link adds to its claim link row (the pending request and its binding, the
//! other-browser confirmation) and the retention delete. Every statement runs in the tenant's
//! `TenantTx`, and every write under the user's `UserLock`.

use jiff::Timestamp;
use kn_config::Secret;
use kn_db::TenantTx;
use sqlx::Row as _;
use uuid::Uuid;

use crate::store::sql::UserLock;

/// A failed statement, or a `UserLock` of another transaction.
pub type Error = sqlx::Error;

/// The user's `MAGIC_LINK` links created in the last `window` (the request's step 5), whatever
/// became of them. The caller holds the user's lock, so parallel requests count in turn.
pub async fn created_within(tx: &mut TenantTx<'_>, lock: &UserLock, window: std::time::Duration) -> Result<i64, Error> {
    lock.check(tx)?;
    let seconds = i64::try_from(window.as_secs()).unwrap_or(i64::MAX);
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM identity.claim_link WHERE tenant_id = $1 AND user_id = $2 \
         AND purpose = 'MAGIC_LINK' AND created_at > clock_timestamp() - make_interval(secs => $3)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(lock.user())
    .bind(seconds as f64)
    .fetch_one(tx.conn())
    .await?;
    Ok(count)
}

/// What a sign-in link row adds to an open link.
#[derive(Debug)]
pub struct SignInColumns {
    /// The digest of the pending request's KV key, on a magic link that a sign-in page asked for.
    pub pending_key: Option<String>,
    /// `sha256(binding)` of the browser that asked.
    pub binding_hash: Option<String>,
    /// The other-browser confirmation's digest, while it lasts.
    pub confirm_hash: Option<Secret<[u8; 32]>>,
    /// The confirmation's end.
    pub confirm_expires_at: Option<Timestamp>,
}

/// The sign-in columns of the open link `link` (locked for update when `lock`).
pub async fn columns(tx: &mut TenantTx<'_>, link: Uuid, lock: bool) -> Result<Option<SignInColumns>, Error> {
    let sql = if lock {
        "SELECT pending_key, binding_hash, confirm_hash, \
         (extract(epoch FROM confirm_expires_at) * 1000000)::bigint \
         FROM identity.claim_link WHERE tenant_id = $1 AND id = $2 \
         AND redeemed_at IS NULL AND revoked_at IS NULL AND expires_at > clock_timestamp() FOR UPDATE"
    } else {
        "SELECT pending_key, binding_hash, confirm_hash, \
         (extract(epoch FROM confirm_expires_at) * 1000000)::bigint \
         FROM identity.claim_link WHERE tenant_id = $1 AND id = $2 \
         AND redeemed_at IS NULL AND revoked_at IS NULL AND expires_at > clock_timestamp()"
    };
    let row = sqlx::query(sql)
        .bind(tx.tenant().as_uuid())
        .bind(link)
        .fetch_optional(tx.conn())
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let confirm: Option<Vec<u8>> = row.try_get(2)?;
    let confirm_hash = confirm.and_then(|bytes| <[u8; 32]>::try_from(bytes.as_slice()).ok().map(Secret::new));
    let expires: Option<i64> = row.try_get(3)?;
    Ok(Some(SignInColumns {
        pending_key: row.try_get(0)?,
        binding_hash: row.try_get(1)?,
        confirm_hash,
        confirm_expires_at: expires.and_then(|micros| Timestamp::from_microsecond(micros).ok()),
    }))
}

/// Stores the other-browser confirmation's digest for `ttl` (redeem step 4).
pub async fn set_confirm(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    link: Uuid,
    hash: &Secret<[u8; 32]>,
    ttl: std::time::Duration,
) -> Result<(), Error> {
    lock.check(tx)?;
    let seconds = i64::try_from(ttl.as_secs()).unwrap_or(i64::MAX);
    sqlx::query(
        "UPDATE identity.claim_link SET confirm_hash = $4, \
         confirm_expires_at = clock_timestamp() + make_interval(secs => $5), updated_at = clock_timestamp() \
         WHERE tenant_id = $1 AND user_id = $2 AND id = $3",
    )
    .bind(tx.tenant().as_uuid())
    .bind(lock.user())
    .bind(link)
    .bind(&hash.expose()[..])
    .bind(seconds as f64)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Revokes `link` as `ineligible` and cancels its unsent mail (redeem step 3).
pub async fn revoke_ineligible(tx: &mut TenantTx<'_>, lock: &UserLock, link: Uuid) -> Result<(), Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "UPDATE identity.claim_link SET revoked_at = clock_timestamp(), revoke_reason = 'ineligible', \
         updated_at = clock_timestamp() WHERE tenant_id = $1 AND user_id = $2 AND id = $3 \
         AND redeemed_at IS NULL AND revoked_at IS NULL",
    )
    .bind(tenant)
    .bind(lock.user())
    .bind(link)
    .execute(tx.conn())
    .await?;
    cancel_mail(tx, lock, &[link]).await
}

/// Cancels the unsent mail of `links`.
pub async fn cancel_mail(tx: &mut TenantTx<'_>, lock: &UserLock, links: &[Uuid]) -> Result<(), Error> {
    lock.check(tx)?;
    sqlx::query(
        "UPDATE identity.delivery_intent SET state = 'CANCELED', sealed_request = NULL, \
         updated_at = clock_timestamp() WHERE tenant_id = $1 AND user_id = $2 AND link_id = ANY($3) \
         AND state IN ('PENDING', 'RETRYING')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(lock.user())
    .bind(links)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Deletes at most `batch` sign-in links of `tx`'s tenant that ended (redeemed, revoked or
/// expired) more than `retention` ago, with their final mail intents (kn-dev spec p5/10 →
/// Retention). A link whose intent a delivery work row references (the automatic invite, spec
/// p2/17 R7) stays: the work row is p2/17's retained decision, and its foreign key restricts the
/// delete. Answers how many links it deleted.
pub async fn delete_spent(tx: &mut TenantTx<'_>, retention: std::time::Duration, batch: i64) -> Result<u64, Error> {
    let seconds = i64::try_from(retention.as_secs()).unwrap_or(i64::MAX);
    let tenant = tx.tenant().as_uuid();
    let links: Vec<Uuid> = sqlx::query_scalar(
        "SELECT l.id FROM identity.claim_link l \
         WHERE l.tenant_id = $1 AND l.purpose IN ('MAGIC_LINK', 'PORTAL_INVITE', 'PORTAL_SIGNUP') \
         AND (l.redeemed_at IS NOT NULL OR l.revoked_at IS NOT NULL OR l.expires_at <= clock_timestamp()) \
         AND GREATEST(COALESCE(l.redeemed_at, l.revoked_at, l.expires_at), l.updated_at) \
             < clock_timestamp() - make_interval(secs => $2) \
         AND NOT EXISTS (SELECT 1 FROM identity.delivery_intent i JOIN identity.delivery_work w \
             ON w.tenant_id = i.tenant_id AND w.intent_id = i.id \
             WHERE i.tenant_id = l.tenant_id AND i.link_id = l.id) \
         ORDER BY l.updated_at LIMIT $3 FOR UPDATE OF l SKIP LOCKED",
    )
    .bind(tenant)
    .bind(seconds as f64)
    .bind(batch)
    .fetch_all(tx.conn())
    .await?;
    if links.is_empty() {
        return Ok(0);
    }
    sqlx::query("DELETE FROM identity.delivery_intent WHERE tenant_id = $1 AND link_id = ANY($2)")
        .bind(tenant)
        .bind(&links)
        .execute(tx.conn())
        .await?;
    let done = sqlx::query("DELETE FROM identity.claim_link WHERE tenant_id = $1 AND id = ANY($2)")
        .bind(tenant)
        .bind(&links)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected())
}
