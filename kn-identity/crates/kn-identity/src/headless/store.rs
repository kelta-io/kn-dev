//! The SQL of link-codes and signups (kn-dev spec p5/11 → Sign-in links): the link-code's lookup
//! in any state (so a redeemed one is told apart from an unknown one), its revocation, the signup
//! throttles' counts, the tenant-wide signup lock, and the open link-codes C10's reconcile reads.
//! Every statement runs in the tenant's `TenantTx`; every write under the user's `UserLock`.

use kn_config::Secret;
use kn_db::TenantTx;
use sqlx::Row as _;
use uuid::Uuid;

use crate::store::sql::UserLock;

/// A failed statement, or a `UserLock` of another transaction.
pub type Error = sqlx::Error;

/// A link-code row with its headless request, in whatever state it is.
#[derive(Debug, Clone)]
pub struct LinkCode {
    /// The link.
    pub id: Uuid,
    /// The user.
    pub user_id: Uuid,
    /// `MAGIC_LINK` or `PORTAL_SIGNUP` (any other purpose is never a link-code).
    pub purpose: String,
    /// The address it was mailed to.
    pub login: String,
    /// The subject generation at mint.
    pub subject_generation: Option<String>,
    /// The headless request's portal app.
    pub client_id: String,
    /// Its redirect URI, byte for byte.
    pub redirect_uri: String,
    /// Its scope.
    pub scope: Vec<String>,
    /// Its `nonce`, for the ID token.
    pub nonce: Option<String>,
    /// BASE64URL(SHA-256(verifier)).
    pub code_challenge: String,
    /// Redeemed already.
    pub redeemed: bool,
    /// Open: neither redeemed nor revoked, and not expired.
    pub open: bool,
}

/// The link-code whose token hashes to `hash`, in any state; locked for update when `lock`. A link
/// without a headless request is none.
pub async fn link_code(tx: &mut TenantTx<'_>, hash: &Secret<[u8; 32]>, lock: bool) -> Result<Option<LinkCode>, Error> {
    let sql = if lock {
        "SELECT id, user_id, purpose, login, subject_generation, client_id, redirect_uri, scope, nonce, \
         code_challenge, redeemed_at IS NOT NULL, \
         (redeemed_at IS NULL AND revoked_at IS NULL AND expires_at > clock_timestamp()) \
         FROM identity.claim_link WHERE tenant_id = $1 AND token_hash = $2 AND client_id IS NOT NULL FOR UPDATE"
    } else {
        "SELECT id, user_id, purpose, login, subject_generation, client_id, redirect_uri, scope, nonce, \
         code_challenge, redeemed_at IS NOT NULL, \
         (redeemed_at IS NULL AND revoked_at IS NULL AND expires_at > clock_timestamp()) \
         FROM identity.claim_link WHERE tenant_id = $1 AND token_hash = $2 AND client_id IS NOT NULL"
    };
    let row = sqlx::query(sql)
        .bind(tx.tenant().as_uuid())
        .bind(&hash.expose()[..])
        .fetch_optional(tx.conn())
        .await?;
    row.map(|row| {
        Ok(LinkCode {
            id: row.try_get(0)?,
            user_id: row.try_get(1)?,
            purpose: row.try_get(2)?,
            login: row.try_get(3)?,
            subject_generation: row.try_get(4)?,
            client_id: row.try_get(5)?,
            redirect_uri: row.try_get(6)?,
            scope: row.try_get(7)?,
            nonce: row.try_get(8)?,
            code_challenge: row.try_get(9)?,
            redeemed: row.try_get(10)?,
            open: row.try_get(11)?,
        })
    })
    .transpose()
}

/// Revokes the open link `link` with `reason` and cancels its unsent mail.
pub async fn revoke(tx: &mut TenantTx<'_>, lock: &UserLock, link: Uuid, reason: &str) -> Result<bool, Error> {
    lock.check(tx)?;
    let done = sqlx::query(
        "UPDATE identity.claim_link SET revoked_at = clock_timestamp(), revoke_reason = $4, \
         updated_at = clock_timestamp() WHERE tenant_id = $1 AND user_id = $2 AND id = $3 \
         AND redeemed_at IS NULL AND revoked_at IS NULL",
    )
    .bind(tx.tenant().as_uuid())
    .bind(lock.user())
    .bind(link)
    .bind(reason)
    .execute(tx.conn())
    .await?;
    crate::magic_link::store::cancel_mail(tx, lock, &[link]).await?;
    Ok(done.rows_affected() == 1)
}

/// The `PORTAL_SIGNUP` links minted for `login` in the last `window`, and the tenant's of the last
/// hour, whatever became of them (Self-signup, steps 6 and 8).
pub async fn signup_counts(
    tx: &mut TenantTx<'_>,
    login: &str,
    window: std::time::Duration,
) -> Result<(i64, i64), Error> {
    let seconds = i64::try_from(window.as_secs()).unwrap_or(i64::MAX);
    let row = sqlx::query(
        "SELECT \
         (SELECT count(*) FROM identity.claim_link WHERE tenant_id = $1 AND purpose = 'PORTAL_SIGNUP' \
          AND login = $2 AND created_at > clock_timestamp() - make_interval(secs => $3)), \
         (SELECT count(*) FROM identity.claim_link WHERE tenant_id = $1 AND purpose = 'PORTAL_SIGNUP' \
          AND created_at > clock_timestamp() - interval '1 hour')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(login)
    .bind(seconds as f64)
    .fetch_one(tx.conn())
    .await?;
    Ok((row.try_get(0)?, row.try_get(1)?))
}

/// The tenant-wide signup lock (Self-signup, step 8): held to the transaction's end, so parallel
/// mints count the tenant's hour in turn. Taken before any `UserLock` of the transaction.
pub async fn lock_signups(tx: &mut TenantTx<'_>) -> Result<(), Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text || ':portal-signup', 0))")
        .bind(tx.tenant().as_uuid().hyphenated().to_string())
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// One open link-code, as C10's reconcile reads it.
#[derive(Debug, Clone)]
pub struct OpenCode {
    /// The link.
    pub id: Uuid,
    /// The user.
    pub user_id: Uuid,
    /// The portal app.
    pub client_id: String,
    /// `MAGIC_LINK` or `PORTAL_SIGNUP`.
    pub purpose: String,
}

/// At most `limit` open link-codes of `tx`'s tenant after `after`, by id.
pub async fn open_codes(tx: &mut TenantTx<'_>, after: Uuid, limit: i64) -> Result<Vec<OpenCode>, Error> {
    let rows = sqlx::query(
        "SELECT id, user_id, client_id, purpose FROM identity.claim_link \
         WHERE tenant_id = $1 AND client_id IS NOT NULL AND redeemed_at IS NULL AND revoked_at IS NULL \
         AND id > $2 ORDER BY id LIMIT $3",
    )
    .bind(tx.tenant().as_uuid())
    .bind(after)
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    rows.iter()
        .map(|row| {
            Ok(OpenCode {
                id: row.try_get(0)?,
                user_id: row.try_get(1)?,
                client_id: row.try_get(2)?,
                purpose: row.try_get(3)?,
            })
        })
        .collect()
}
