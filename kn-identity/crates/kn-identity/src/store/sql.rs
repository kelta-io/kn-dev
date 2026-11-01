//! kn-identity's tables (schema `identity`, migrations `0001_identity.sql`): every statement in
//! one place, each in the transaction kind its table needs. Tenant tables only through a
//! [`TenantTx`]; `client_secret` only through a [`PlatformTx`] (rule 4).

use jiff::Timestamp;
use kn_config::Secret;
use kn_db::{PlatformTx, TenantTx, TxId};
use sqlx::Row as _;
use uuid::Uuid;

use crate::util::sha256;

/// The user id an unknown login reads, so every attempt reads a credential row (finding 8).
pub const NO_USER: Uuid = Uuid::from_u128(0);

/// Proof that the user lock is held in a transaction (spec p1/09b → user lock): the grant
/// writes take one, so a path without the lock does not compile. Only [`lock_user`] makes one,
/// and a write checks the lock belongs to its own transaction.
#[derive(Debug)]
pub struct UserLock {
    user: Uuid,
    tx: TxId,
}

impl UserLock {
    /// The locked user.
    pub fn user(&self) -> Uuid {
        self.user
    }

    fn check(&self, tx: &TenantTx<'_>) -> Result<(), sqlx::Error> {
        if self.tx == tx.id() {
            Ok(())
        } else {
            Err(sqlx::Error::Protocol(
                "the user lock belongs to another transaction".into(),
            ))
        }
    }
}

/// The 64-bit key of the user lock: the first 8 bytes of SHA-256(tenant ‖ user).
pub fn user_lock_key(tenant: Uuid, user: Uuid) -> i64 {
    let mut input = [0_u8; 32];
    input[..16].copy_from_slice(tenant.as_bytes());
    input[16..].copy_from_slice(user.as_bytes());
    let digest = sha256(&input);
    let mut key = [0_u8; 8];
    key.copy_from_slice(&digest[..8]);
    i64::from_be_bytes(key)
}

/// Takes the user lock first in `tx` (`pg_advisory_xact_lock`), before any row lock.
pub async fn lock_user(tx: &mut TenantTx<'_>, user: Uuid) -> Result<UserLock, sqlx::Error> {
    let key = user_lock_key(tx.tenant().as_uuid(), user);
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(key)
        .execute(tx.conn())
        .await?;
    Ok(UserLock { user, tx: tx.id() })
}

/// The database clock of `tx` (`now()`, the transaction's start): `createdAt` of a session and
/// the tokens' `iat` compare with `statusChangedAt` on this clock (spec 09b finding 2).
pub async fn now(tx: &mut TenantTx<'_>) -> Result<Timestamp, sqlx::Error> {
    let micros: i64 = sqlx::query_scalar("SELECT (extract(epoch FROM now()) * 1000000)::bigint")
        .fetch_one(tx.conn())
        .await?;
    Ok(Timestamp::from_microsecond(micros).unwrap_or(Timestamp::UNIX_EPOCH))
}

fn ts(micros: Option<i64>) -> Option<Timestamp> {
    micros.and_then(|m| Timestamp::from_microsecond(m).ok())
}

/// A stored password credential.
pub struct Credential {
    /// The row.
    pub id: Uuid,
    /// The user.
    pub user_id: Uuid,
    /// The stored hash.
    pub password_hash: Secret<String>,
    /// Consecutive failures.
    pub failed_attempts: i32,
    /// The lock's end, if locked.
    pub locked_until: Option<Timestamp>,
    /// Set by `kn bootstrap`'s password; 09b enforces it.
    pub force_change: bool,
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credential")
            .field("id", &self.id)
            .field("user_id", &self.user_id)
            .field("failed_attempts", &self.failed_attempts)
            .field("locked_until", &self.locked_until)
            .finish_non_exhaustive()
    }
}

impl Credential {
    /// Whether the lock is in force at `now`.
    pub fn is_locked(&self, now: Timestamp) -> bool {
        self.locked_until.is_some_and(|until| until > now)
    }
}

const CREDENTIAL: &str = "SELECT id, user_id, password_hash, failed_attempts, \
     (extract(epoch FROM locked_until) * 1000000)::bigint, force_change \
     FROM identity.password_credential WHERE tenant_id = $1 AND user_id = $2";

/// The credential of `user` (an unknown login reads [`NO_USER`]).
pub async fn credential(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Option<Credential>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(CREDENTIAL)
        .bind(tenant)
        .bind(user)
        .fetch_optional(tx.conn())
        .await?;
    row.map(|row| {
        Ok(Credential {
            id: row.try_get(0)?,
            user_id: row.try_get(1)?,
            password_hash: Secret::new(row.try_get(2)?),
            failed_attempts: row.try_get(3)?,
            locked_until: ts(row.try_get(4)?),
            force_change: row.try_get(5)?,
        })
    })
    .transpose()
}

/// Whether `user` has a credential.
pub async fn has_credential(tx: &mut TenantTx<'_>, user: Uuid) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM identity.password_credential WHERE tenant_id = $1 AND user_id = $2)",
    )
    .bind(tenant)
    .bind(user)
    .fetch_one(tx.conn())
    .await
}

/// One failed check of a credential that is not locked (R12): adds 1, or starts a fresh count
/// when an old lock ran out; reaching `threshold` locks for `duration_seconds`. A locked
/// credential is not counted and its lock is not extended. Atomic under concurrent failures.
pub async fn count_failure(
    tx: &mut TenantTx<'_>,
    credential: Uuid,
    threshold: i32,
    duration_seconds: u64,
) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "UPDATE identity.password_credential SET \
         failed_attempts = CASE WHEN locked_until IS NOT NULL THEN 1 ELSE failed_attempts + 1 END, \
         locked_until = CASE WHEN (CASE WHEN locked_until IS NOT NULL THEN 1 ELSE failed_attempts + 1 END) >= $3 \
             THEN now() + make_interval(secs => $4::double precision) ELSE NULL END, \
         updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND (locked_until IS NULL OR locked_until <= now())",
    )
    .bind(tenant)
    .bind(credential)
    .bind(threshold)
    .bind(duration_seconds as f64)
    .execute(tx.conn())
    .await
    .map(drop)
}

/// A success: the count and the lock reset.
pub async fn reset_failures(tx: &mut TenantTx<'_>, credential: Uuid) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "UPDATE identity.password_credential SET failed_attempts = 0, locked_until = NULL, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND (failed_attempts <> 0 OR locked_until IS NOT NULL)",
    )
    .bind(tenant)
    .bind(credential)
    .execute(tx.conn())
    .await
    .map(drop)
}

/// The rehash guard (finding 12): writes `new` only when the stored hash is still `old`. Answers
/// whether it wrote.
pub async fn rehash(
    tx: &mut TenantTx<'_>,
    credential: Uuid,
    old: &Secret<String>,
    new: &Secret<String>,
) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "UPDATE identity.password_credential SET password_hash = $3, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND password_hash = $4",
    )
    .bind(tenant)
    .bind(credential)
    .bind(new.expose())
    .bind(old.expose())
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Inserts `user`'s first credential. `Ok(false)` when one exists (`UNIQUE (tenant_id,
/// user_id)` refuses a second).
pub async fn insert_credential(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    hash: &Secret<String>,
    force_change: bool,
) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "INSERT INTO identity.password_credential \
         (id, tenant_id, user_id, password_hash, password_set_at, force_change, updated_at) \
         VALUES ($1, $2, $3, $4, now(), $5, now()) ON CONFLICT (tenant_id, user_id) DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .bind(user)
    .bind(hash.expose())
    .bind(force_change)
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Deletes `user`'s credential (`kn bootstrap --reset-admin-credential`).
pub async fn delete_credential(tx: &mut TenantTx<'_>, user: Uuid) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query("DELETE FROM identity.password_credential WHERE tenant_id = $1 AND user_id = $2")
        .bind(tenant)
        .bind(user)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected() == 1)
}

/// A new claim link's row.
#[derive(Debug)]
pub struct NewLink<'a> {
    /// The user.
    pub user_id: Uuid,
    /// The token's SHA-256.
    pub token_hash: &'a Secret<[u8; 32]>,
    /// The email at mint.
    pub login: &'a str,
    /// The expiry.
    pub expires_at: Timestamp,
    /// The minting caller's tenant (none for `kn bootstrap`).
    pub created_by_tenant_id: Option<Uuid>,
    /// The minting caller (none for `kn bootstrap`).
    pub created_by_user_id: Option<Uuid>,
    /// A platform admin or `kn bootstrap` minted it.
    pub minted_by_platform_admin: bool,
}

/// Why an insert of a link failed.
#[derive(Debug, thiserror::Error)]
pub enum LinkInsertError {
    /// Another open link of the user exists (the partial unique index).
    #[error("another open link exists")]
    OpenLinkExists,
    /// Any other database error.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

fn is_unique_violation(error: &sqlx::Error, constraint: &str) -> bool {
    error
        .as_database_error()
        .is_some_and(|e| e.code().as_deref() == Some("23505") && e.constraint() == Some(constraint))
}

/// Inserts a link and answers its id. A concurrent mint's open link answers
/// [`LinkInsertError::OpenLinkExists`] (the caller retries once after revoking it).
pub async fn insert_link(tx: &mut TenantTx<'_>, link: &NewLink<'_>) -> Result<Uuid, LinkInsertError> {
    let tenant = tx.tenant().as_uuid();
    let id = Uuid::now_v7();
    let expires = link.expires_at.as_microsecond();
    let result = sqlx::query(
        "INSERT INTO identity.claim_link (id, tenant_id, user_id, token_hash, login, expires_at, \
         created_by_tenant_id, created_by_user_id, minted_by_platform_admin, updated_at) \
         VALUES ($1, $2, $3, $4, $5, to_timestamp($6::double precision / 1000000), $7, $8, $9, now())",
    )
    .bind(id)
    .bind(tenant)
    .bind(link.user_id)
    .bind(&link.token_hash.expose()[..])
    .bind(link.login)
    .bind(expires as f64)
    .bind(link.created_by_tenant_id)
    .bind(link.created_by_user_id)
    .bind(link.minted_by_platform_admin)
    .execute(tx.conn())
    .await;
    match result {
        Ok(_) => Ok(id),
        Err(e) if is_unique_violation(&e, "claim_link_one_open") => Err(LinkInsertError::OpenLinkExists),
        Err(e) => Err(e.into()),
    }
}

/// Revokes `user`'s open links with `reason`; answers their ids. With `before`, only links
/// created before it (the `kn.inval.principal` rule, finding 16).
pub async fn revoke_open_links(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    reason: &str,
    before: Option<Timestamp>,
) -> Result<Vec<Uuid>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query_scalar(
        "UPDATE identity.claim_link SET revoked_at = now(), revoke_reason = $3, updated_at = now() \
         WHERE tenant_id = $1 AND user_id = $2 AND redeemed_at IS NULL AND revoked_at IS NULL \
         AND ($4::double precision IS NULL OR created_at < to_timestamp($4::double precision / 1000000)) \
         RETURNING id",
    )
    .bind(tenant)
    .bind(user)
    .bind(reason)
    .bind(before.map(|t| t.as_microsecond() as f64))
    .fetch_all(tx.conn())
    .await
}

/// An open link found by its token hash.
#[derive(Debug, Clone)]
pub struct OpenLink {
    /// The link.
    pub id: Uuid,
    /// The user.
    pub user_id: Uuid,
    /// The email at mint.
    pub login: String,
    /// A platform admin or `kn bootstrap` minted it.
    pub minted_by_platform_admin: bool,
}

/// The open, unexpired link whose token hashes to `hash`, locked for update when `lock`.
pub async fn open_link(
    tx: &mut TenantTx<'_>,
    hash: &Secret<[u8; 32]>,
    lock: bool,
) -> Result<Option<OpenLink>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let sql = if lock {
        "SELECT id, user_id, login, minted_by_platform_admin FROM identity.claim_link \
         WHERE tenant_id = $1 AND token_hash = $2 AND redeemed_at IS NULL AND revoked_at IS NULL \
         AND expires_at > now() FOR UPDATE"
    } else {
        "SELECT id, user_id, login, minted_by_platform_admin FROM identity.claim_link \
         WHERE tenant_id = $1 AND token_hash = $2 AND redeemed_at IS NULL AND revoked_at IS NULL \
         AND expires_at > now()"
    };
    let row = sqlx::query(sql)
        .bind(tenant)
        .bind(&hash.expose()[..])
        .fetch_optional(tx.conn())
        .await?;
    row.map(|row| {
        Ok(OpenLink {
            id: row.try_get(0)?,
            user_id: row.try_get(1)?,
            login: row.try_get(2)?,
            minted_by_platform_admin: row.try_get(3)?,
        })
    })
    .transpose()
}

/// Revokes one link with `reason`.
pub async fn revoke_link(tx: &mut TenantTx<'_>, link: Uuid, reason: &str) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "UPDATE identity.claim_link SET revoked_at = now(), revoke_reason = $3, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND redeemed_at IS NULL AND revoked_at IS NULL",
    )
    .bind(tenant)
    .bind(link)
    .bind(reason)
    .execute(tx.conn())
    .await
    .map(drop)
}

/// Marks a link redeemed.
pub async fn redeem_link(tx: &mut TenantTx<'_>, link: Uuid) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "UPDATE identity.claim_link SET redeemed_at = now(), updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND redeemed_at IS NULL AND revoked_at IS NULL",
    )
    .bind(tenant)
    .bind(link)
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() == 1)
}

/// The users of `tx`'s tenant with an open link, and each link's email (the sweep).
pub async fn users_with_open_links(tx: &mut TenantTx<'_>) -> Result<Vec<(Uuid, String)>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(
        "SELECT user_id, login FROM identity.claim_link \
         WHERE tenant_id = $1 AND redeemed_at IS NULL AND revoked_at IS NULL",
    )
    .bind(tenant)
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(|r| Ok((r.try_get(0)?, r.try_get(1)?))).collect()
}

/// A new grant and its generation-0 token (code redemption or direct login).
#[derive(Debug)]
pub struct NewGrant<'a> {
    /// The grant id (UUIDv7).
    pub id: Uuid,
    /// The client.
    pub client_id: &'a str,
    /// The session's public id; none for direct login.
    pub session_sid: Option<Uuid>,
    /// The redeemed code's SHA-256; none for direct login.
    pub code_hash: Option<&'a Secret<[u8; 32]>>,
    /// The granted scopes.
    pub scope: &'a [String],
    /// The sign-in time.
    pub auth_time: Timestamp,
    /// `password` when asked.
    pub acr: Option<&'a str>,
    /// The access token's `jti`.
    pub access_jti: Uuid,
    /// The access token's expiry.
    pub access_expires_at: Timestamp,
}

/// Why a grant insert failed.
#[derive(Debug, thiserror::Error)]
pub enum GrantInsertError {
    /// Another redemption of the same code inserted first (`code_hash` is unique).
    #[error("the code was redeemed concurrently")]
    CodeReused,
    /// Any other database error.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// Inserts a grant and its generation-0 token, under the user lock.
pub async fn insert_grant(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    grant: &NewGrant<'_>,
) -> Result<(), GrantInsertError> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let expires = grant.access_expires_at.as_microsecond() as f64;
    let result = sqlx::query(
        "INSERT INTO identity.grant (id, tenant_id, user_id, client_id, session_sid, code_hash, scope, \
         auth_time, acr, expires_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, to_timestamp($8::double precision / 1000000), $9, \
         to_timestamp($10::double precision / 1000000), now())",
    )
    .bind(grant.id)
    .bind(tenant)
    .bind(lock.user())
    .bind(grant.client_id)
    .bind(grant.session_sid)
    .bind(grant.code_hash.map(|h| h.expose().to_vec()))
    .bind(grant.scope)
    .bind(grant.auth_time.as_microsecond() as f64)
    .bind(grant.acr)
    .bind(expires)
    .execute(tx.conn())
    .await;
    match result {
        Ok(_) => {}
        Err(e) if is_unique_violation(&e, "grant_code_hash_key") => return Err(GrantInsertError::CodeReused),
        Err(e) => return Err(e.into()),
    }
    sqlx::query(
        "INSERT INTO identity.grant_token (id, tenant_id, grant_id, generation, access_jti, access_expires_at) \
         VALUES ($1, $2, $3, 0, $4, to_timestamp($5::double precision / 1000000))",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .bind(grant.id)
    .bind(grant.access_jti)
    .bind(expires)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Revokes the grant of a redeemed code (reason `code-reuse`, C13), under the user lock.
/// Answers whether a grant was revoked now.
pub async fn revoke_grant_by_code(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    code_hash: &Secret<[u8; 32]>,
) -> Result<bool, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "UPDATE identity.grant SET revoked_at = now(), revoke_reason = 'code-reuse', updated_at = now() \
         WHERE tenant_id = $1 AND user_id = $2 AND code_hash = $3 AND revoked_at IS NULL",
    )
    .bind(tenant)
    .bind(lock.user())
    .bind(&code_hash.expose()[..])
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() == 1)
}

/// What userinfo needs of an access token's grant: when it was created, if it is not revoked.
pub async fn live_grant_of_jti(tx: &mut TenantTx<'_>, jti: Uuid) -> Result<Option<Timestamp>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let micros: Option<i64> = sqlx::query_scalar(
        "SELECT (extract(epoch FROM g.created_at) * 1000000)::bigint FROM identity.grant_token t \
         JOIN identity.grant g ON g.tenant_id = t.tenant_id AND g.id = t.grant_id \
         WHERE t.tenant_id = $1 AND t.access_jti = $2 AND g.revoked_at IS NULL",
    )
    .bind(tenant)
    .bind(jti)
    .fetch_optional(tx.conn())
    .await?;
    Ok(ts(micros))
}

/// A confidential client's stored secret hash.
pub async fn client_secret_hash(
    tx: &mut PlatformTx<'_>,
    client_id: &str,
) -> Result<Option<Secret<[u8; 32]>>, sqlx::Error> {
    let bytes: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT secret_hash FROM identity.client_secret WHERE client_id = $1")
            .bind(client_id)
            .fetch_optional(tx.conn())
            .await?;
    Ok(bytes
        .and_then(|b| <[u8; 32]>::try_from(b.as_slice()).ok())
        .map(Secret::new))
}

/// Stores (or replaces) a client's secret hash.
pub async fn set_client_secret_hash(
    tx: &mut PlatformTx<'_>,
    client_id: &str,
    hash: &Secret<[u8; 32]>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO identity.client_secret (id, client_id, secret_hash, updated_at) VALUES ($1, $2, $3, now()) \
         ON CONFLICT (client_id) DO UPDATE SET secret_hash = EXCLUDED.secret_hash, updated_at = now()",
    )
    .bind(Uuid::now_v7())
    .bind(client_id)
    .bind(&hash.expose()[..])
    .execute(tx.conn())
    .await
    .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_lock_key_is_stable_and_per_user() {
        let t = Uuid::from_u128(1);
        let a = user_lock_key(t, Uuid::from_u128(2));
        assert_eq!(a, user_lock_key(t, Uuid::from_u128(2)));
        assert_ne!(a, user_lock_key(t, Uuid::from_u128(3)));
        assert_ne!(a, user_lock_key(Uuid::from_u128(4), Uuid::from_u128(2)));
    }
}
