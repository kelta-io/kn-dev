//! The SQL of `identity.mfa_factor` and `identity.mfa_recovery_code` (kn-dev spec p5/05 C5), every
//! statement under the user lock of a `TenantTx`.

use jiff::Timestamp;
use kn_config::Secret;
use kn_db::TenantTx;
use sqlx::Row as _;
use uuid::Uuid;

use crate::store::sql::UserLock;

/// A factor as stored. The sealed seed is a `Secret`; nothing here is `Serialize`.
pub struct Factor {
    /// The id.
    pub id: Uuid,
    /// The user.
    pub user_id: Uuid,
    /// `totp`.
    pub kind: String,
    /// The sealed seed.
    pub seed_sealed: Secret<Vec<u8>>,
    /// The key that sealed it.
    pub key_id: String,
    /// The last accepted step.
    pub last_step: i64,
    /// Failed attempts since the last success or lock that ran out.
    pub failed_attempts: i32,
    /// Locks in a row.
    pub lock_count: i32,
    /// The lock's end.
    pub locked_until: Option<Timestamp>,
    /// When the last lock notice was staged.
    pub lock_notice_at: Option<Timestamp>,
    /// Enrolled at.
    pub created_at: Timestamp,
    /// The last successful challenge.
    pub last_used_at: Option<Timestamp>,
}

impl std::fmt::Debug for Factor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Factor")
            .field("id", &self.id)
            .field("user_id", &self.user_id)
            .finish_non_exhaustive()
    }
}

impl Factor {
    /// Locked at `now`.
    pub fn is_locked(&self, now: Timestamp) -> bool {
        self.locked_until.is_some_and(|until| until > now)
    }
}

macro_rules! columns {
    () => {
        "id, user_id, kind, seed_sealed, key_id, last_step, failed_attempts, lock_count, \
     (extract(epoch FROM locked_until) * 1000000)::bigint, (extract(epoch FROM lock_notice_at) * 1000000)::bigint, \
     (extract(epoch FROM created_at) * 1000000)::bigint, (extract(epoch FROM last_used_at) * 1000000)::bigint"
    };
}

fn ts(micros: Option<i64>) -> Option<Timestamp> {
    micros.and_then(|m| Timestamp::from_microsecond(m).ok())
}

fn factor_row(row: &sqlx::postgres::PgRow) -> Result<Factor, sqlx::Error> {
    Ok(Factor {
        id: row.try_get(0)?,
        user_id: row.try_get(1)?,
        kind: row.try_get(2)?,
        seed_sealed: Secret::new(row.try_get(3)?),
        key_id: row.try_get(4)?,
        last_step: row.try_get(5)?,
        failed_attempts: row.try_get(6)?,
        lock_count: row.try_get(7)?,
        locked_until: ts(row.try_get(8)?),
        lock_notice_at: ts(row.try_get(9)?),
        created_at: ts(row.try_get(10)?).unwrap_or(Timestamp::UNIX_EPOCH),
        last_used_at: ts(row.try_get(11)?),
    })
}

/// The locked user's factor, locked for update.
pub async fn factor_for_update(tx: &mut TenantTx<'_>, lock: &UserLock) -> Result<Option<Factor>, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(concat!(
        "SELECT ",
        columns!(),
        " FROM identity.mfa_factor WHERE tenant_id = $1 AND user_id = $2 FOR UPDATE"
    ))
    .bind(tenant)
    .bind(lock.user())
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(factor_row).transpose()
}

/// The factor `id` of the transaction's tenant, without a lock (the reset reads the owner first,
/// then locks the owner).
pub async fn factor_by_id(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Factor>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(concat!(
        "SELECT ",
        columns!(),
        " FROM identity.mfa_factor WHERE tenant_id = $1 AND id = $2"
    ))
    .bind(tenant)
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(factor_row).transpose()
}

/// The factor of `user`, without a lock (the status read).
pub async fn factor_of(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Option<Factor>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(concat!(
        "SELECT ",
        columns!(),
        " FROM identity.mfa_factor WHERE tenant_id = $1 AND user_id = $2"
    ))
    .bind(tenant)
    .bind(user)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(factor_row).transpose()
}

/// Every factor id of the transaction's tenant with its user (the rewrap runner).
pub async fn factor_owners(tx: &mut TenantTx<'_>) -> Result<Vec<(Uuid, Uuid)>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query("SELECT id, user_id FROM identity.mfa_factor WHERE tenant_id = $1 ORDER BY id")
        .bind(tenant)
        .fetch_all(tx.conn())
        .await?;
    rows.iter().map(|r| Ok((r.try_get(0)?, r.try_get(1)?))).collect()
}

/// A new factor and its codes' hashes, under the lock. `false` when the user has one already.
#[allow(clippy::too_many_arguments)]
pub async fn insert_factor(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    id: Uuid,
    seed_sealed: &Secret<Vec<u8>>,
    key_id: &str,
    last_step: i64,
    codes: &[Secret<[u8; 32]>],
) -> Result<bool, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let inserted = sqlx::query(
        "INSERT INTO identity.mfa_factor (id, tenant_id, user_id, kind, seed_sealed, key_id, last_step, created_at) \
         VALUES ($1, $2, $3, 'totp', $4, $5, $6, clock_timestamp()) ON CONFLICT (tenant_id, user_id) DO NOTHING",
    )
    .bind(id)
    .bind(tenant)
    .bind(lock.user())
    .bind(seed_sealed.expose())
    .bind(key_id)
    .bind(last_step)
    .execute(tx.conn())
    .await?;
    if inserted.rows_affected() != 1 {
        return Ok(false);
    }
    let hashes: Vec<Vec<u8>> = codes.iter().map(|c| c.expose().to_vec()).collect();
    let ids: Vec<Uuid> = codes.iter().map(|_| Uuid::now_v7()).collect();
    sqlx::query(
        "INSERT INTO identity.mfa_recovery_code (id, tenant_id, factor_id, code_hash) \
         SELECT c.id, $1, $2, c.h FROM unnest($3::uuid[], $4::bytea[]) AS c(id, h)",
    )
    .bind(tenant)
    .bind(id)
    .bind(&ids)
    .bind(&hashes)
    .execute(tx.conn())
    .await?;
    Ok(true)
}

/// A success (C7 step 4): the count, the lock and the lock count cleared, `last_step` and
/// `last_used_at` set; with `rewrapped`, the seed sealed again under the current key.
pub async fn record_success(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    factor: Uuid,
    last_step: Option<i64>,
    rewrapped: Option<(&Secret<Vec<u8>>, &str)>,
) -> Result<(), sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "UPDATE identity.mfa_factor SET failed_attempts = 0, locked_until = NULL, lock_count = 0, \
         last_used_at = clock_timestamp(), last_step = COALESCE($4, last_step), \
         seed_sealed = COALESCE($5, seed_sealed), key_id = COALESCE($6, key_id) \
         WHERE tenant_id = $1 AND user_id = $2 AND id = $3",
    )
    .bind(tenant)
    .bind(lock.user())
    .bind(factor)
    .bind(last_step)
    .bind(rewrapped.map(|(sealed, _)| sealed.expose().clone()))
    .bind(rewrapped.map(|(_, key)| key.to_owned()))
    .execute(tx.conn())
    .await
    .map(drop)
}

/// A rewrap alone (the runner), guarded by the key id read.
pub async fn rewrap(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    factor: Uuid,
    old_key: &str,
    sealed: &Secret<Vec<u8>>,
    key_id: &str,
) -> Result<bool, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "UPDATE identity.mfa_factor SET seed_sealed = $5, key_id = $6 \
         WHERE tenant_id = $1 AND user_id = $2 AND id = $3 AND key_id = $4",
    )
    .bind(tenant)
    .bind(lock.user())
    .bind(factor)
    .bind(old_key)
    .bind(sealed.expose())
    .bind(key_id)
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() == 1)
}

/// A failure's new state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failed {
    /// The count after this failure.
    pub failed_attempts: i32,
    /// The lock count after it (raised when it locked).
    pub lock_count: i32,
    /// The lock it set, when it locked.
    pub locked_until: Option<Timestamp>,
}

/// A failure (C7 step 5): the count raised, from 1 again when a lock ran out; at `max_failures`
/// the factor locks for `lock_length(lock_count + 1)` seconds.
pub async fn record_failure(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    factor: &Factor,
    now: Timestamp,
    limits: &crate::settings::Mfa,
) -> Result<Failed, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let ran_out = factor.locked_until.is_some_and(|until| until <= now);
    let failed_attempts = if ran_out {
        1
    } else {
        factor.failed_attempts.saturating_add(1)
    };
    let (lock_count, locked_until) = if failed_attempts >= limits.max_failures {
        let count = factor.lock_count.saturating_add(1);
        let length = jiff::SignedDuration::from_secs(limits.lock_length(count));
        (count, Some(now.checked_add(length).unwrap_or(now)))
    } else {
        (factor.lock_count, None)
    };
    // A lock that ran out is cleared by the next failure; a running count keeps no stale end.
    let clear_lock = ran_out || locked_until.is_some();
    sqlx::query(
        "UPDATE identity.mfa_factor SET failed_attempts = $4, lock_count = $5, \
         locked_until = CASE WHEN $6::double precision IS NOT NULL THEN to_timestamp($6::double precision / 1000000) \
                             WHEN $7 THEN NULL ELSE locked_until END \
         WHERE tenant_id = $1 AND user_id = $2 AND id = $3",
    )
    .bind(tenant)
    .bind(lock.user())
    .bind(factor.id)
    .bind(if locked_until.is_some() { 0 } else { failed_attempts })
    .bind(lock_count)
    .bind(locked_until.map(crate::store::sql::micros_f64))
    .bind(clear_lock)
    .execute(tx.conn())
    .await?;
    Ok(Failed {
        failed_attempts,
        lock_count,
        locked_until,
    })
}

/// Marks the lock notice staged now.
pub async fn lock_notice_staged(tx: &mut TenantTx<'_>, lock: &UserLock, factor: Uuid) -> Result<(), sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "UPDATE identity.mfa_factor SET lock_notice_at = clock_timestamp() WHERE tenant_id = $1 AND user_id = $2 AND id = $3",
    )
    .bind(tenant)
    .bind(lock.user())
    .bind(factor)
    .execute(tx.conn())
    .await
    .map(drop)
}

/// The unused code of `factor` whose hash is `hash`, spent (C7 step 3). `true` on a hit.
pub async fn spend_code(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    factor: Uuid,
    hash: &Secret<[u8; 32]>,
) -> Result<bool, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "UPDATE identity.mfa_recovery_code SET used_at = clock_timestamp() \
         WHERE tenant_id = $1 AND factor_id = $2 AND code_hash = $3 AND used_at IS NULL",
    )
    .bind(tenant)
    .bind(factor)
    .bind(hash.expose().as_slice())
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() == 1)
}

/// The unused codes of `factor`.
pub async fn codes_left(tx: &mut TenantTx<'_>, factor: Uuid) -> Result<u32, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM identity.mfa_recovery_code WHERE tenant_id = $1 AND factor_id = $2 AND used_at IS NULL",
    )
    .bind(tenant)
    .bind(factor)
    .fetch_one(tx.conn())
    .await?;
    Ok(u32::try_from(left).unwrap_or(u32::MAX))
}

/// Deletes the locked user's factor `id` (its codes cascade). `true` when it existed.
pub async fn delete_factor(tx: &mut TenantTx<'_>, lock: &UserLock, id: Uuid) -> Result<bool, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query("DELETE FROM identity.mfa_factor WHERE tenant_id = $1 AND user_id = $2 AND id = $3")
        .bind(tenant)
        .bind(lock.user())
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected() == 1)
}

/// The `auth_time` of the grant whose access token has `jti`, while the grant is live (C11 →
/// Step-up).
pub async fn grant_auth_time(tx: &mut TenantTx<'_>, user: Uuid, jti: Uuid) -> Result<Option<Timestamp>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let micros: Option<i64> = sqlx::query_scalar(
        "SELECT (extract(epoch FROM g.auth_time) * 1000000)::bigint FROM identity.grant_token t \
         JOIN identity.grant g ON g.tenant_id = t.tenant_id AND g.id = t.grant_id \
         WHERE t.tenant_id = $1 AND t.access_jti = $2 AND g.user_id = $3 AND g.revoked_at IS NULL",
    )
    .bind(tenant)
    .bind(jti)
    .bind(user)
    .fetch_optional(tx.conn())
    .await?;
    Ok(ts(micros))
}
