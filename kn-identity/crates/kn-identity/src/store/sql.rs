//! kn-identity's tables (schema `identity`, migrations `0001_identity.sql`): every statement in
//! one place, each in the transaction kind its table needs. Tenant tables only through a
//! [`TenantTx`]; `client_secret` only through a [`PlatformTx`] (rule 4).

use jiff::Timestamp;
use kn_config::Secret;
use kn_db::{PlatformTx, TenantTx, TxId};
use sqlx::Row as _;
use uuid::Uuid;

pub use crate::assignments::Bound;

pub mod apps;
pub mod consent;
pub mod device;
pub mod erase;
pub mod federation;
pub mod history;
pub mod impersonation;

/// The user id an unknown login reads, so every attempt reads a credential row (finding 8).
pub const NO_USER: Uuid = Uuid::from_u128(0);

/// Proof that the user lock is held in a transaction (spec p1/09b → user lock): the grant
/// writes take one, so a path without the lock does not compile. Only [`lock_user`] makes one,
/// and a write checks the lock belongs to its own transaction.
///
/// The revoke procedure with the lock compiles:
///
/// ```no_run
/// # use kn_identity::store::revoke::{Reason, Revocations, Selector};
/// # use kn_identity::store::sql::lock_user;
/// # async fn revoke(outbox: &kn_outbox::Outbox, tx: &mut kn_db::TenantTx<'_>, user: uuid::Uuid, grant: uuid::Uuid) {
/// let lock = lock_user(tx, user).await.unwrap();
/// let mut revocations = Revocations::new();
/// let _ = revocations.revoke(outbox, tx, &lock, Selector::Grant(grant), Reason::SignOut).await;
/// # }
/// ```
///
/// Without one it does not (spec p1/09b §6 `identity_store::ui::revoke_needs_a_user_lock`):
///
/// ```compile_fail
/// # use kn_identity::store::revoke::{Reason, Revocations, Selector};
/// # async fn revoke(outbox: &kn_outbox::Outbox, tx: &mut kn_db::TenantTx<'_>, grant: uuid::Uuid) {
/// let mut revocations = Revocations::new();
/// let _ = revocations.revoke(outbox, tx, Selector::Grant(grant), Reason::SignOut).await;
/// # }
/// ```
///
/// and no code outside this module can make one without taking the lock:
///
/// ```compile_fail
/// # use kn_identity::store::sql::UserLock;
/// # fn forge(tx: &kn_db::TenantTx<'_>, user: uuid::Uuid) -> UserLock {
/// UserLock { user, tx: tx.id() }
/// # }
/// ```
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

    pub(crate) fn check(&self, tx: &TenantTx<'_>) -> Result<(), sqlx::Error> {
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
    core_identity_data::browser_enrollment::user_lock_key(tenant, user)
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

/// [`lock_user`] without waiting (kn-dev spec p5/03 request step 4, review finding 3): `None`
/// when another transaction holds the lock.
pub async fn try_lock_user(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Option<UserLock>, sqlx::Error> {
    let key = user_lock_key(tx.tenant().as_uuid(), user);
    let taken: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
        .bind(key)
        .fetch_one(tx.conn())
        .await?;
    Ok(taken.then(|| UserLock { user, tx: tx.id() }))
}

/// The database clock of `tx` (`now()`, the transaction's start): `createdAt` of a session and
/// the tokens' `iat` compare with `statusChangedAt` on this clock (spec 09b finding 2).
pub async fn now(tx: &mut TenantTx<'_>) -> Result<Timestamp, sqlx::Error> {
    let micros: i64 = sqlx::query_scalar("SELECT (extract(epoch FROM now()) * 1000000)::bigint")
        .fetch_one(tx.conn())
        .await?;
    Ok(Timestamp::from_microsecond(micros).unwrap_or(Timestamp::UNIX_EPOCH))
}

/// Fresh database time after metadata/user lock waits. This deliberately does not change
/// `now()` semantics used by existing grant/session issuance timestamps.
pub async fn fresh_now(tx: &mut TenantTx<'_>) -> Result<Timestamp, sqlx::Error> {
    let micros: i64 = sqlx::query_scalar("SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint")
        .fetch_one(tx.conn())
        .await?;
    Timestamp::from_microsecond(micros)
        .map_err(|_| sqlx::Error::Protocol("invalid fresh identity database clock".into()))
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
    /// The well-known password of a local stack (kn-dev spec ops/dev-quickstart C2): it counts only
    /// at a loopback issuer's own address. `crate::oidc::signin::check_credential` enforces it.
    pub loopback_only: bool,
    /// When the password was set: its expiry is computed from it at sign-in (kn-dev spec p5/04 C7).
    pub password_set_at: Timestamp,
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
     (extract(epoch FROM locked_until) * 1000000)::bigint, force_change, \
     (extract(epoch FROM password_set_at) * 1000000)::bigint, loopback_only \
     FROM identity.password_credential WHERE tenant_id = $1 AND user_id = $2";

const CREDENTIAL_FOR_UPDATE: &str = "SELECT id, user_id, password_hash, failed_attempts, \
     (extract(epoch FROM locked_until) * 1000000)::bigint, force_change, \
     (extract(epoch FROM password_set_at) * 1000000)::bigint, loopback_only \
     FROM identity.password_credential WHERE tenant_id = $1 AND user_id = $2 FOR UPDATE";

/// The credential of `user` (an unknown login reads [`NO_USER`]).
pub async fn credential(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Option<Credential>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(CREDENTIAL)
        .bind(tenant)
        .bind(user)
        .fetch_optional(tx.conn())
        .await?;
    row.as_ref().map(credential_row).transpose()
}

/// The locked user's credential, its row locked until the transaction ends: sign-in's re-check
/// that the hash it verified is still the stored one (spec p1/09b, review finding 7).
pub async fn credential_for_update(tx: &mut TenantTx<'_>, lock: &UserLock) -> Result<Option<Credential>, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(CREDENTIAL_FOR_UPDATE)
        .bind(tenant)
        .bind(lock.user())
        .fetch_optional(tx.conn())
        .await?;
    row.as_ref().map(credential_row).transpose()
}

fn credential_row(row: &sqlx::postgres::PgRow) -> Result<Credential, sqlx::Error> {
    Ok(Credential {
        id: row.try_get(0)?,
        user_id: row.try_get(1)?,
        password_hash: Secret::new(row.try_get(2)?),
        failed_attempts: row.try_get(3)?,
        locked_until: ts(row.try_get(4)?),
        force_change: row.try_get(5)?,
        password_set_at: ts(row.try_get(6)?).ok_or_else(|| sqlx::Error::Protocol("password_set_at".into()))?,
        loopback_only: row.try_get(7)?,
    })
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
             THEN clock_timestamp() + make_interval(secs => $4::double precision) ELSE NULL END, \
         updated_at = clock_timestamp() \
         WHERE tenant_id = $1 AND id = $2 AND (locked_until IS NULL OR locked_until <= clock_timestamp())",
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

/// A password change (spec p1/09b → Password change): writes `new` with 09a's rehash guard
/// (only while the stored hash is still `old`), `password_set_at = now()`, a reset failure count
/// and lock, `force_change = false` and no loopback-only mark. Takes the user lock, so it runs in
/// the transaction that revokes the user's grants. Answers whether it wrote; `false` is a concurrent change, claim or
/// rehash (`409`, finding 14).
pub async fn change_password(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    credential: Uuid,
    old: &Secret<String>,
    new: &Secret<String>,
    history_depth: u32,
    node_depth: Option<u32>,
) -> Result<bool, sqlx::Error> {
    lock.check(tx)?;
    credential_fence(tx, lock, false).await?;
    let tenant = tx.tenant().as_uuid();
    // Kn-dev spec p9/09 R29: the depth the person's nodes ask, which the tenant's prune keeps.
    let done = sqlx::query(
        "UPDATE identity.password_credential SET password_hash = $4, password_set_at = now(), \
         failed_attempts = 0, locked_until = NULL, force_change = false, loopback_only = false, \
         updated_at = now(), \
         node_history_depth = $6 \
         WHERE tenant_id = $1 AND id = $2 AND user_id = $3 AND password_hash = $5",
    )
    .bind(tenant)
    .bind(credential)
    .bind(lock.user())
    .bind(new.expose())
    .bind(old.expose())
    .bind(node_depth.map(|d| i16::try_from(d).unwrap_or(i16::MAX)))
    .execute(tx.conn())
    .await?;
    if done.rows_affected() == 1 {
        credential_fence(tx, lock, true).await?;
        // A replace keeps the hash it replaced (kn-dev spec p5/04 C5), in this transaction.
        history::insert(tx, lock, old).await?;
        history::prune(tx, lock, history_depth).await?;
        crate::delivery::store::cancel_links(tx, lock)
            .await
            .map_err(|_| sqlx::Error::Protocol("credential link cancellation unavailable".into()))?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Kn-dev spec p9/09 R34: the users with a live grant recorded with the node-bound method
/// `method` (its node is not the tenant).
pub async fn users_of_method(tx: &mut TenantTx<'_>, method: Uuid) -> Result<Vec<Uuid>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT DISTINCT user_id FROM identity.grant WHERE tenant_id = $1 AND sign_in_method_id = $2 \
         AND sign_in_method_node <> $1 AND revoked_at IS NULL ORDER BY user_id",
    )
    .bind(tx.tenant().as_uuid())
    .bind(method)
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(|row| row.try_get("user_id")).collect()
}

/// Kn-dev spec p9/09 R29: records on the locked user's credential the history depth the
/// person's nodes ask (`None`: the tenant's), which the tenant's prune keeps.
pub async fn set_node_history_depth(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    depth: Option<u32>,
) -> Result<(), sqlx::Error> {
    lock.check(tx)?;
    sqlx::query(
        "UPDATE identity.password_credential SET node_history_depth = $3 WHERE tenant_id = $1 AND user_id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(lock.user())
    .bind(depth.map(|d| i16::try_from(d).unwrap_or(i16::MAX)))
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// How a first credential counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// The user chose the password: it signs them in.
    Chosen,
    /// Someone else set it (`kn bootstrap`): the first sign-in must change it.
    MustChange,
    /// The well-known password of a local stack (kn-dev spec ops/dev-quickstart C1): no forced
    /// change, and it counts only at a loopback issuer's own address.
    LoopbackOnly,
}

/// Inserts `user`'s first credential. `Ok(false)` when one exists (`UNIQUE (tenant_id,
/// user_id)` refuses a second).
pub async fn insert_credential(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    hash: &Secret<String>,
    standing: Standing,
) -> Result<bool, sqlx::Error> {
    let lock = lock_user(tx, user).await?;
    credential_fence(tx, &lock, false).await?;
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "INSERT INTO identity.password_credential \
         (id, tenant_id, user_id, password_hash, password_set_at, force_change, loopback_only, updated_at) \
         VALUES ($1, $2, $3, $4, now(), $5, $6, now()) ON CONFLICT (tenant_id, user_id) DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .bind(user)
    .bind(hash.expose())
    .bind(standing == Standing::MustChange)
    .bind(standing == Standing::LoopbackOnly)
    .execute(tx.conn())
    .await?;
    if done.rows_affected() == 1 {
        credential_fence(tx, &lock, true).await?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Applies an administrative forced-change mutation under the user lock. Even an already
/// flagged credential advances the epoch for this distinct committed reset; the caller also
/// revokes grants/sessions and commits its new purpose-bound link/intent atomically.
pub async fn force_password_change(tx: &mut TenantTx<'_>, lock: &UserLock) -> Result<bool, sqlx::Error> {
    lock.check(tx)?;
    credential_fence(tx, lock, false).await?;
    let done = sqlx::query("UPDATE identity.password_credential SET force_change=true,updated_at=clock_timestamp() WHERE tenant_id=$1 AND user_id=$2")
        .bind(tx.tenant().as_uuid()).bind(lock.user()).execute(tx.conn()).await?;
    if done.rows_affected() == 1 {
        credential_fence(tx, lock, true).await?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Lifts the locked user's lockout (kn-dev spec p5/04 C10): `failed_attempts = 0` and no
/// `locked_until`. Nothing else of the credential changes. `Ok(false)` when it has none.
pub async fn unlock(tx: &mut TenantTx<'_>, lock: &UserLock, credential: Uuid) -> Result<bool, sqlx::Error> {
    lock.check(tx)?;
    let done = sqlx::query(
        "UPDATE identity.password_credential SET failed_attempts = 0, locked_until = NULL, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND user_id = $3",
    )
    .bind(tx.tenant().as_uuid())
    .bind(credential)
    .bind(lock.user())
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Deletes `user`'s credential (`kn bootstrap --reset-admin-credential`).
pub async fn delete_credential(tx: &mut TenantTx<'_>, user: Uuid) -> Result<bool, sqlx::Error> {
    let lock = lock_user(tx, user).await?;
    credential_fence(tx, &lock, false).await?;
    let tenant = tx.tenant().as_uuid();
    let removed: Option<String> = sqlx::query_scalar(
        "DELETE FROM identity.password_credential WHERE tenant_id = $1 AND user_id = $2 RETURNING password_hash",
    )
    .bind(tenant)
    .bind(user)
    .fetch_optional(tx.conn())
    .await?;
    if let Some(removed) = removed {
        credential_fence(tx, &lock, true).await?;
        // The removed hash stays in the history, and the older entries with it, so the next first
        // password is checked against it too (kn-dev spec p5/04 C5, review finding 8).
        history::insert(tx, &lock, &Secret::new(removed)).await?;
        crate::delivery::store::cancel_links(tx, &lock)
            .await
            .map_err(|_| sqlx::Error::Protocol("credential link cancellation unavailable".into()))?;
        Ok(true)
    } else {
        Ok(false)
    }
}

// Every establishment/replacement/reset shares one monotone credential fence. Rehash and
// failed attempts deliberately do not call this helper. Sanitized errors contain no row data.
async fn credential_fence(tx: &mut TenantTx<'_>, lock: &UserLock, advance: bool) -> Result<(), sqlx::Error> {
    let result = if advance {
        crate::delivery::store::advance_credential(tx, lock).await
    } else {
        crate::delivery::store::credential_epoch(tx, lock).await
    };
    result
        .map(|_| ())
        .map_err(|_| sqlx::Error::Protocol("credential security fence unavailable".into()))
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

fn is_unique_violation(error: &sqlx::Error, constraint: &str) -> bool {
    error
        .as_database_error()
        .is_some_and(|e| e.code().as_deref() == Some("23505") && e.constraint() == Some(constraint))
}

/// Revokes `user`'s open links with `reason`; answers their ids. With `before`, only links
/// created before it (the `kn.inval.principal` rule, finding 16). A `PORTAL_SIGNUP` link stays:
/// its user is a `PENDING_ACTIVATION` signup user, whom core's activation itself checks against
/// the link's email and subject generation at the token endpoint (kn-dev spec p5/11 → The link-code
/// at the token endpoint, step 4), and activation's own principal event must not end the link
/// it is redeeming.
pub async fn revoke_open_links(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    reason: &str,
    before: Option<Timestamp>,
) -> Result<Vec<Uuid>, sqlx::Error> {
    revoke_open_links_but(tx, user, reason, before, false).await
}

/// [`revoke_open_links`]; with `keep_activating`, a link that activates its pending invitee
/// (kn-dev spec p9/07 R22) stays too: the sweep's rule for a `PENDING_ACTIVATION` user.
pub async fn revoke_open_links_but(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    reason: &str,
    before: Option<Timestamp>,
    keep_activating: bool,
) -> Result<Vec<Uuid>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query_scalar(
        "UPDATE identity.claim_link SET revoked_at = now(), revoke_reason = $3, updated_at = now() \
         WHERE tenant_id = $1 AND user_id = $2 AND redeemed_at IS NULL AND revoked_at IS NULL \
         AND purpose <> 'PORTAL_SIGNUP' AND NOT ($5 AND activates_user) \
         AND ($4::double precision IS NULL OR created_at < to_timestamp($4::double precision / 1000000)) \
         RETURNING id",
    )
    .bind(tenant)
    .bind(user)
    .bind(reason)
    .bind(before.map(|t| t.as_microsecond() as f64))
    .bind(keep_activating)
    .fetch_all(tx.conn())
    .await
}

/// Revokes `user`'s open credential-class links (every purpose but `EMAIL_VERIFICATION`, kn-dev
/// spec p5/03 C6) as `superseded`; answers their ids. A redeemed sign-in link ends them (kn-dev
/// spec p5/10 → Redeem, step 5) and leaves an open verification link alone.
pub async fn supersede_credential_links(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Vec<Uuid>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query_scalar(
        "UPDATE identity.claim_link SET revoked_at = now(), revoke_reason = 'superseded', updated_at = now() \
         WHERE tenant_id = $1 AND user_id = $2 AND redeemed_at IS NULL AND revoked_at IS NULL \
         AND purpose <> 'EMAIL_VERIFICATION' RETURNING id",
    )
    .bind(tenant)
    .bind(user)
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
    /// Captured purpose; the client cannot choose it.
    pub purpose: String,
    /// Captured semantic generation; old unfenced links remain distinguishable.
    pub subject_generation: Option<String>,
    /// Captured credential mutation epoch.
    pub credential_epoch: Option<i64>,
    /// A reset link's pending request: its KV key digest (kn-dev spec p5/03 C5).
    pub pending_key: Option<String>,
    /// A reset link's `sha256(binding)` of the pending request's browser cookie.
    pub binding_hash: Option<String>,
    /// A link-code's portal app (kn-dev spec p5/11): such a link is redeemed only at the token
    /// endpoint, and every hosted page refuses it as expired, unspent.
    pub client_id: Option<String>,
    /// Redeeming it activates its `PENDING_ACTIVATION` user (kn-dev spec p9/07 R22).
    pub activates_user: bool,
}

/// The open, unexpired link whose token hashes to `hash`, locked for update when `lock`.
pub async fn open_link(
    tx: &mut TenantTx<'_>,
    hash: &Secret<[u8; 32]>,
    lock: bool,
) -> Result<Option<OpenLink>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let sql = if lock {
        "SELECT id, user_id, login, minted_by_platform_admin, purpose, subject_generation, credential_epoch, pending_key, binding_hash, client_id, activates_user FROM identity.claim_link \
         WHERE tenant_id = $1 AND token_hash = $2 AND redeemed_at IS NULL AND revoked_at IS NULL \
         AND expires_at > clock_timestamp() FOR UPDATE"
    } else {
        "SELECT id, user_id, login, minted_by_platform_admin, purpose, subject_generation, credential_epoch, pending_key, binding_hash, client_id, activates_user FROM identity.claim_link \
         WHERE tenant_id = $1 AND token_hash = $2 AND redeemed_at IS NULL AND revoked_at IS NULL \
         AND expires_at > clock_timestamp()"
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
            purpose: row.try_get(4)?,
            subject_generation: row.try_get(5)?,
            credential_epoch: row.try_get(6)?,
            pending_key: row.try_get(7)?,
            binding_hash: row.try_get(8)?,
            client_id: row.try_get(9)?,
            activates_user: row.try_get(10)?,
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

/// A link a redeem cannot use, with why: `open_link` answers nothing for these, as for an unknown
/// token, so `claim-link.redeem-failed` asks here (spec p2/11 → One answer for every failure).
#[derive(Debug, Clone)]
pub struct FailedLink {
    /// The link.
    pub id: Uuid,
    /// Its user.
    pub user_id: Uuid,
    /// `redeemed`, `revoked` or `expired`.
    pub reason: &'static str,
    /// Its purpose, for the entry's `purpose` (kn-dev spec p5/10 C17).
    pub purpose: String,
}

/// The link of `hash` in any state, `None` for an unknown token. A link still open was refused
/// on its subject, so it reads as `expired`: that is the page the caller saw.
pub async fn failed_link(tx: &mut TenantTx<'_>, hash: &Secret<[u8; 32]>) -> Result<Option<FailedLink>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(
        "SELECT id, user_id, redeemed_at IS NOT NULL, revoked_at IS NOT NULL, purpose FROM identity.claim_link \
         WHERE tenant_id = $1 AND token_hash = $2",
    )
    .bind(tenant)
    .bind(&hash.expose()[..])
    .fetch_optional(tx.conn())
    .await?;
    row.map(|row| {
        let (redeemed, revoked): (bool, bool) = (row.try_get(2)?, row.try_get(3)?);
        Ok(FailedLink {
            id: row.try_get(0)?,
            user_id: row.try_get(1)?,
            reason: match (redeemed, revoked) {
                (true, _) => "redeemed",
                (_, true) => "revoked",
                _ => "expired",
            },
            purpose: row.try_get(4)?,
        })
    })
    .transpose()
}

/// Marks a link redeemed.
/// Whether `link` is a mailed link (kn-dev spec p5/03 → Terms): its delivery intent is
/// `ACCEPTED`. A handed-over or bootstrap link has no intent and is not mailed.
pub async fn link_mailed(tx: &mut TenantTx<'_>, link: Uuid) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM identity.delivery_intent \
         WHERE tenant_id = $1 AND link_id = $2 AND state = 'ACCEPTED')",
    )
    .bind(tenant)
    .bind(link)
    .fetch_one(tx.conn())
    .await
}

/// How many links of `purpose` were created in the last `window` (kn-dev spec p5/03 throttles):
/// `user`'s, or the whole tenant's when `None`; and the oldest one's age in seconds.
pub async fn links_since(
    tx: &mut TenantTx<'_>,
    user: Option<Uuid>,
    purpose: &str,
    window: std::time::Duration,
) -> Result<(i64, Option<f64>), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(
        "SELECT count(*), extract(epoch FROM clock_timestamp() - min(created_at))::double precision \
         FROM identity.claim_link WHERE tenant_id = $1 AND purpose = $2 AND ($3::uuid IS NULL OR user_id = $3) \
         AND created_at > clock_timestamp() - make_interval(secs => $4::double precision)",
    )
    .bind(tenant)
    .bind(purpose)
    .bind(user)
    .bind(window.as_secs_f64())
    .fetch_one(tx.conn())
    .await?;
    Ok((row.try_get(0)?, row.try_get(1)?))
}

/// Whether `user` has an open, unexpired link of one of `purposes`.
pub async fn has_open_link(tx: &mut TenantTx<'_>, user: Uuid, purposes: &[&str]) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let purposes: Vec<String> = purposes.iter().map(|p| (*p).to_owned()).collect();
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM identity.claim_link WHERE tenant_id = $1 AND user_id = $2 \
         AND purpose = ANY($3) AND redeemed_at IS NULL AND revoked_at IS NULL AND expires_at > clock_timestamp())",
    )
    .bind(tenant)
    .bind(user)
    .bind(&purposes)
    .fetch_one(tx.conn())
    .await
}

/// A class of links the clean-up deletes together ([`delete_ended_links`]).
#[derive(Debug, Clone, Copy)]
pub struct LinkClass {
    /// Its purposes.
    pub purposes: &'static [&'static str],
    /// An expired link that was never redeemed or revoked goes too. Off where that link still
    /// decides something: it is at most one per user.
    pub expired: bool,
}

/// Deletes up to `limit` of the tenant's links of `class` that ended more than `retention` ago,
/// with their final mail intents; answers how many links it deleted. It is the only delete of a
/// link besides a user's erasure. Two kinds of link stay: one whose mail is not settled yet, and
/// one whose intent a delivery work row names (the automatic invite, spec p2/17 R7: the work row
/// is the kept decision, and its foreign key restricts the delete).
pub async fn delete_ended_links(
    tx: &mut TenantTx<'_>,
    class: LinkClass,
    retention: std::time::Duration,
    limit: i64,
) -> Result<u64, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT l.id FROM identity.claim_link l WHERE l.tenant_id = $1 AND l.purpose = ANY($2) \
         AND (l.redeemed_at IS NOT NULL OR l.revoked_at IS NOT NULL OR ($3 AND l.expires_at <= clock_timestamp())) \
         AND greatest(coalesce(l.redeemed_at, l.revoked_at, l.expires_at), l.updated_at) \
             < clock_timestamp() - make_interval(secs => $4::double precision) \
         AND NOT EXISTS (SELECT 1 FROM identity.delivery_intent i WHERE i.tenant_id = l.tenant_id AND i.link_id = l.id \
             AND (i.state IN ('PENDING', 'RETRYING') OR EXISTS (SELECT 1 FROM identity.delivery_work w \
                 WHERE w.tenant_id = i.tenant_id AND w.intent_id = i.id))) \
         ORDER BY l.updated_at LIMIT $5 FOR UPDATE OF l SKIP LOCKED",
    )
    .bind(tenant)
    .bind(class.purposes)
    .bind(class.expired)
    .bind(retention.as_secs_f64())
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    if ids.is_empty() {
        return Ok(0);
    }
    sqlx::query("DELETE FROM identity.delivery_intent WHERE tenant_id = $1 AND link_id = ANY($2)")
        .bind(tenant)
        .bind(&ids)
        .execute(tx.conn())
        .await?;
    let deleted = sqlx::query("DELETE FROM identity.claim_link WHERE tenant_id = $1 AND id = ANY($2)")
        .bind(tenant)
        .bind(&ids)
        .execute(tx.conn())
        .await?;
    Ok(deleted.rows_affected())
}

/// Revokes the locked user's open `EMAIL_VERIFICATION` link (kn-dev spec p5/03: after a stamp
/// answered `204`). Answers the revoked ids.
pub async fn revoke_open_verification(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    reason: &str,
) -> Result<Vec<Uuid>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let links: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE identity.claim_link SET revoked_at = clock_timestamp(), revoke_reason = $3, updated_at = clock_timestamp() \
         WHERE tenant_id = $1 AND user_id = $2 AND purpose = 'EMAIL_VERIFICATION' \
         AND redeemed_at IS NULL AND revoked_at IS NULL RETURNING id",
    )
    .bind(tenant)
    .bind(lock.user())
    .bind(reason)
    .fetch_all(tx.conn())
    .await?;
    sqlx::query(
        "UPDATE identity.delivery_intent SET state = 'CANCELED', sealed_request = NULL, updated_at = clock_timestamp() \
         WHERE tenant_id = $1 AND user_id = $2 AND link_id = ANY($3) AND state IN ('PENDING', 'RETRYING')",
    )
    .bind(tenant)
    .bind(lock.user())
    .bind(&links)
    .execute(tx.conn())
    .await?;
    Ok(links)
}

/// Cancels the unsent intent of the locked user's `link`.
pub async fn cancel_link_intent(tx: &mut TenantTx<'_>, lock: &UserLock, link: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE identity.delivery_intent SET state = 'CANCELED', sealed_request = NULL, updated_at = clock_timestamp() \
         WHERE tenant_id = $1 AND user_id = $2 AND link_id = $3 AND state IN ('PENDING', 'RETRYING')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(lock.user())
    .bind(link)
    .execute(tx.conn())
    .await
    .map(drop)
}

/// Redeems `link` while it is open; `false` when it was not (a parallel redemption won).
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
         WHERE tenant_id = $1 AND redeemed_at IS NULL AND revoked_at IS NULL \
         AND purpose <> 'PORTAL_SIGNUP'",
    )
    .bind(tenant)
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(|r| Ok((r.try_get(0)?, r.try_get(1)?))).collect()
}

/// Which grant holders a sweep reads (spec 09b → Ending access).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holders {
    /// Every user with an unrevoked grant.
    All,
    /// The users with an unrevoked grant created before a status change.
    CreatedBefore(Timestamp),
    /// The users with an unrevoked grant some token of which may still be valid
    /// (`expires_at` ahead; the gap sweep, finding 20).
    Unexpired,
}

/// The distinct users of `tx`'s tenant with an unrevoked grant that `holders` selects, as its user
/// or as the principal acting in a delegated grant (kn-dev spec p5/01 C16): a missed status change
/// of either ends the grant.
pub async fn grant_holders(tx: &mut TenantTx<'_>, holders: Holders) -> Result<Vec<Uuid>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let query = match holders {
        Holders::All => sqlx::query_scalar(
            "SELECT DISTINCT h FROM identity.grant, LATERAL (VALUES (user_id), (actor_user_id)) AS v(h) \
             WHERE tenant_id = $1 AND revoked_at IS NULL AND h IS NOT NULL",
        )
        .bind(tenant),
        Holders::CreatedBefore(at) => sqlx::query_scalar(
            "SELECT DISTINCT h FROM identity.grant, LATERAL (VALUES (user_id), (actor_user_id)) AS v(h) \
             WHERE tenant_id = $1 AND revoked_at IS NULL AND h IS NOT NULL \
             AND created_at < to_timestamp($2::double precision / 1000000)",
        )
        .bind(tenant)
        .bind(micros_f64(at)),
        Holders::Unexpired => sqlx::query_scalar(
            "SELECT DISTINCT h FROM identity.grant, LATERAL (VALUES (user_id), (actor_user_id)) AS v(h) \
             WHERE tenant_id = $1 AND revoked_at IS NULL AND h IS NOT NULL AND expires_at > now()",
        )
        .bind(tenant),
    };
    query.fetch_all(tx.conn()).await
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
    /// The session's `amr` (kn-dev spec p5/05 C18): a refresh issues it again.
    pub amr: &'a [String],
    /// The access token's `jti`.
    pub access_jti: Uuid,
    /// The access token's expiry.
    pub access_expires_at: Timestamp,
    /// The generation-0 refresh token, for a client with `refreshTokens`.
    pub refresh: Option<NewRefresh>,
    /// What a native or device grant records (kn-dev spec p8/03 R6, R12, R18).
    pub device: DeviceFields<'a>,
    /// The org assignment the grant is bound to (kn-dev spec p9/02 R17, C4); `bound_at` is the
    /// insert's `now()`.
    pub binding: Bound,
    /// The `auth-methods` row the session signed in with, when not the password method (R20).
    pub sign_in_method: Option<&'a str>,
    /// (kn-dev spec p9/09 R34) Its id and node, the password method's included.
    pub method: Option<crate::session::MethodId>,
}

/// The live grants of the locked user for `client_id`, oldest first (kn-dev spec p8/07 C13: the
/// cap of live grants per URL client).
pub async fn live_user_grants(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    client_id: &str,
) -> Result<Vec<Uuid>, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    sqlx::query_scalar(
        "SELECT id FROM identity.grant WHERE tenant_id = $1 AND user_id = $2 AND client_id = $3 \
         AND revoked_at IS NULL AND expires_at > now() ORDER BY created_at, id",
    )
    .bind(tenant)
    .bind(lock.user())
    .bind(client_id)
    .fetch_all(tx.conn())
    .await
}

/// The fields of a grant a device session lists, and its key (kn-dev spec p8/03 R12).
#[derive(Clone, Copy, Debug, Default)]
pub struct DeviceFields<'a> {
    /// The DPoP key's thumbprint a bound family's refreshes need.
    pub dpop_jkt: Option<&'a str>,
    /// The request's `User-Agent`, cut and cleaned ([`user_agent`]).
    pub user_agent: Option<&'a str>,
    /// The grant came from the device authorization grant (`grant_type` `device_code`).
    pub device_code: bool,
    /// The resource URI a URL client's grant binds (kn-dev spec p8/07 C13).
    pub resource: Option<&'a str>,
}

/// The longest `User-Agent` a grant keeps, in bytes (kn-dev spec p8/03 R12).
pub const MAX_USER_AGENT_BYTES: usize = 256;

/// A request's `User-Agent` as a grant keeps it (kn-dev spec p8/03 R12): control characters
/// replaced by U+FFFD, then at most [`MAX_USER_AGENT_BYTES`] bytes cut at a character boundary.
/// `None` for no header or an empty one.
pub fn user_agent(headers: &axum::http::HeaderMap) -> Option<String> {
    let raw = headers.get(axum::http::header::USER_AGENT)?;
    let text = String::from_utf8_lossy(raw.as_bytes());
    let cleaned: String = text
        .chars()
        .map(|c| if c.is_control() { '\u{FFFD}' } else { c })
        .collect();
    let mut end = cleaned.len().min(MAX_USER_AGENT_BYTES);
    while !cleaned.is_char_boundary(end) {
        end -= 1;
    }
    let cut = cleaned[..end].trim();
    (!cut.is_empty()).then(|| cut.to_owned())
}

/// A refresh token to store: only its hash (spec 09b C2).
#[derive(Debug)]
pub struct NewRefresh {
    /// SHA-256 of the token.
    pub hash: Secret<[u8; 32]>,
    /// The token's own expiry: the earlier of now + idle and the family's end.
    pub expires_at: Timestamp,
    /// The family's absolute end (`identity.grant.refresh_expires_at`).
    pub family_expires_at: Timestamp,
}

pub(crate) fn micros_f64(t: Timestamp) -> f64 {
    t.as_microsecond() as f64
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
    // When no token of the grant can still be valid (finding 20).
    let grant_expires = grant
        .refresh
        .as_ref()
        .map_or(grant.access_expires_at, |r| r.expires_at.max(grant.access_expires_at));
    let result = sqlx::query(
        "INSERT INTO identity.grant (id, tenant_id, user_id, client_id, session_sid, code_hash, scope, \
         auth_time, acr, expires_at, refresh_expires_at, updated_at, grant_type, amr, dpop_jkt, user_agent, \
         last_used_at, resource, org_assignment_id, org_node_id, bound_at, sign_in_method, sign_in_method_id, \
         sign_in_method_node) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, to_timestamp($8::double precision / 1000000), $9, \
         to_timestamp($10::double precision / 1000000), to_timestamp($11::double precision / 1000000), now(), \
         CASE WHEN $15 THEN 'device_code' WHEN $6::bytea IS NULL THEN 'password' ELSE 'authorization_code' END, \
         $12, $13, $14, now(), $16, $17, $18, now(), $19, $20, $21)",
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
    .bind(micros_f64(grant_expires))
    .bind(grant.refresh.as_ref().map(|r| micros_f64(r.family_expires_at)))
    .bind(grant.amr)
    .bind(grant.device.dpop_jkt)
    .bind(grant.device.user_agent)
    .bind(grant.device.device_code)
    .bind(grant.device.resource)
    .bind(grant.binding.assignment)
    .bind(grant.binding.node)
    .bind(grant.sign_in_method)
    .bind(grant.method.map(|m| m.id))
    .bind(grant.method.map(|m| m.stored_node(tenant)))
    .execute(tx.conn())
    .await;
    match result {
        Ok(_) => {}
        Err(e) if is_unique_violation(&e, "grant_code_hash_key") => return Err(GrantInsertError::CodeReused),
        Err(e) => return Err(e.into()),
    }
    insert_token(
        tx,
        grant.id,
        0,
        grant.access_jti,
        grant.access_expires_at,
        grant.refresh.as_ref().map(|r| (&r.hash, r.expires_at)),
    )
    .await?;
    Ok(())
}

async fn insert_token(
    tx: &mut TenantTx<'_>,
    grant: Uuid,
    generation: i32,
    access_jti: Uuid,
    access_expires_at: Timestamp,
    refresh: Option<(&Secret<[u8; 32]>, Timestamp)>,
) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "INSERT INTO identity.grant_token (id, tenant_id, grant_id, generation, access_jti, access_expires_at, \
         refresh_hash, refresh_expires_at) \
         VALUES ($1, $2, $3, $4, $5, to_timestamp($6::double precision / 1000000), $7, \
         to_timestamp($8::double precision / 1000000))",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .bind(grant)
    .bind(generation)
    .bind(access_jti)
    .bind(micros_f64(access_expires_at))
    .bind(refresh.map(|(hash, _)| hash.expose().to_vec()))
    .bind(refresh.map(|(_, at)| micros_f64(at)))
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// A refresh token's row and its grant, as the refresh grant and the revocation endpoint read
/// them (spec 09b steps 4–6). Holds no token value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefreshRow {
    /// The grant token's id.
    pub token_id: Uuid,
    /// Its generation.
    pub generation: i32,
    /// When it was spent, if it was.
    pub rotated_at: Option<Timestamp>,
    /// The token's own expiry.
    pub expires_at: Option<Timestamp>,
    /// The grant.
    pub grant: GrantRow,
}

/// A grant, as the token paths read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantRow {
    /// The grant id.
    pub id: Uuid,
    /// Its user.
    pub user_id: Uuid,
    /// Its client.
    pub client_id: String,
    /// The browser session's public id; none for direct login.
    pub session_sid: Option<Uuid>,
    /// The granted scopes.
    pub scope: Vec<String>,
    /// The sign-in time.
    pub auth_time: Timestamp,
    /// The `acr`, when asked.
    pub acr: Option<String>,
    /// The session's `amr` (kn-dev spec p5/05 C18).
    pub amr: Vec<String>,
    /// The family's absolute end.
    pub refresh_expires_at: Option<Timestamp>,
    /// When it was revoked, if it was.
    pub revoked_at: Option<Timestamp>,
    /// When it was made (database clock).
    pub created_at: Timestamp,
    /// The DPoP key a bound family's refreshes need (kn-dev spec p8/03 R8).
    pub dpop_jkt: Option<String>,
    /// The resource URI a URL client's grant binds (kn-dev spec p8/07 C13).
    pub resource: Option<String>,
    /// The org assignment it is bound to (kn-dev spec p9/02 C4).
    pub binding: Bound,
    /// When it was bound (database clock; R34 compares whole seconds).
    pub bound_at: Timestamp,
    /// The `auth-methods` row its session signed in with, `None` for the password method (R20).
    pub sign_in_method: Option<String>,
    /// (kn-dev spec p9/09 R34) That row's id; `None` only on a grant older than the slice whose
    /// method migration 0023 found no row for.
    pub sign_in_method_id: Option<Uuid>,
    /// (R34) Its node: the tenant's id for a tenant-wide method.
    pub sign_in_method_node: Option<Uuid>,
}

impl GrantRow {
    /// The recorded method as a device approval carries it to its grant (R34).
    pub fn method_id(&self, tenant: Uuid) -> Option<crate::session::MethodId> {
        self.sign_in_method_id.map(|id| crate::session::MethodId {
            id,
            node: self.sign_in_method_node.filter(|node| *node != tenant),
        })
    }

    /// The method this grant recorded (kn-dev spec p9/09 R34).
    pub fn method_record(&self) -> crate::session::MethodRecord<'_> {
        crate::session::MethodRecord::new(
            self.sign_in_method.as_deref(),
            self.sign_in_method_id,
            self.sign_in_method_node,
        )
    }
}

fn grant_row(row: &sqlx::postgres::PgRow) -> Result<GrantRow, sqlx::Error> {
    Ok(GrantRow {
        id: row.try_get("grant_id")?,
        user_id: row.try_get("user_id")?,
        client_id: row.try_get("client_id")?,
        session_sid: row.try_get("session_sid")?,
        scope: row.try_get("scope")?,
        auth_time: ts(row.try_get("auth_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
        acr: row.try_get("acr")?,
        amr: row.try_get("amr")?,
        refresh_expires_at: ts(row.try_get("family_expires_us")?),
        revoked_at: ts(row.try_get("revoked_us")?),
        created_at: ts(row.try_get("created_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
        dpop_jkt: row.try_get("dpop_jkt")?,
        resource: row.try_get("resource")?,
        binding: Bound {
            assignment: row.try_get("org_assignment_id")?,
            node: row.try_get("org_node_id")?,
        },
        bound_at: ts(row.try_get("bound_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
        sign_in_method: row.try_get("sign_in_method")?,
        sign_in_method_id: row.try_get("sign_in_method_id")?,
        sign_in_method_node: row.try_get("sign_in_method_node")?,
    })
}

fn refresh_row(row: &sqlx::postgres::PgRow) -> Result<RefreshRow, sqlx::Error> {
    Ok(RefreshRow {
        token_id: row.try_get("token_id")?,
        generation: row.try_get("generation")?,
        rotated_at: ts(row.try_get("rotated_us")?),
        expires_at: ts(row.try_get("token_expires_us")?),
        grant: grant_row(row)?,
    })
}

/// Finds a refresh token by its hash, without a lock (refresh step 4; revocation step 3).
pub async fn refresh_token(tx: &mut TenantTx<'_>, hash: &Secret<[u8; 32]>) -> Result<Option<RefreshRow>, sqlx::Error> {
    const SQL: &str = "SELECT t.id AS token_id, t.generation, \
         (extract(epoch FROM t.rotated_at) * 1000000)::bigint AS rotated_us, \
         (extract(epoch FROM t.refresh_expires_at) * 1000000)::bigint AS token_expires_us, \
         g.id AS grant_id, g.user_id, g.client_id, g.session_sid, g.scope, g.acr, g.amr, g.dpop_jkt, g.resource, \
         (extract(epoch FROM g.auth_time) * 1000000)::bigint AS auth_us, \
         (extract(epoch FROM g.refresh_expires_at) * 1000000)::bigint AS family_expires_us, \
         (extract(epoch FROM g.revoked_at) * 1000000)::bigint AS revoked_us, \
         (extract(epoch FROM g.created_at) * 1000000)::bigint AS created_us, \
         g.org_assignment_id, g.org_node_id, g.sign_in_method, g.sign_in_method_id, g.sign_in_method_node, \
         (extract(epoch FROM g.bound_at) * 1000000)::bigint AS bound_us \
         FROM identity.grant_token t JOIN identity.grant g ON g.tenant_id = t.tenant_id AND g.id = t.grant_id \
         WHERE t.tenant_id = $1 AND t.refresh_hash = $2";
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(SQL)
        .bind(tenant)
        .bind(hash.expose().to_vec())
        .fetch_optional(tx.conn())
        .await?;
    row.as_ref().map(refresh_row).transpose()
}

/// Re-reads a grant token and its grant `FOR UPDATE` under the user lock (refresh step 9).
pub async fn refresh_token_for_update(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    token_id: Uuid,
) -> Result<Option<RefreshRow>, sqlx::Error> {
    const SQL: &str = "SELECT t.id AS token_id, t.generation, \
         (extract(epoch FROM t.rotated_at) * 1000000)::bigint AS rotated_us, \
         (extract(epoch FROM t.refresh_expires_at) * 1000000)::bigint AS token_expires_us, \
         g.id AS grant_id, g.user_id, g.client_id, g.session_sid, g.scope, g.acr, g.amr, g.dpop_jkt, g.resource, \
         (extract(epoch FROM g.auth_time) * 1000000)::bigint AS auth_us, \
         (extract(epoch FROM g.refresh_expires_at) * 1000000)::bigint AS family_expires_us, \
         (extract(epoch FROM g.revoked_at) * 1000000)::bigint AS revoked_us, \
         (extract(epoch FROM g.created_at) * 1000000)::bigint AS created_us, \
         g.org_assignment_id, g.org_node_id, g.sign_in_method, g.sign_in_method_id, g.sign_in_method_node, \
         (extract(epoch FROM g.bound_at) * 1000000)::bigint AS bound_us \
         FROM identity.grant_token t JOIN identity.grant g ON g.tenant_id = t.tenant_id AND g.id = t.grant_id \
         WHERE t.tenant_id = $1 AND t.id = $2 AND g.user_id = $3 FOR UPDATE OF t, g";
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(SQL)
        .bind(tenant)
        .bind(token_id)
        .bind(lock.user())
        .fetch_optional(tx.conn())
        .await?;
    row.as_ref().map(refresh_row).transpose()
}

/// The next generation of a family (refresh step 9).
#[derive(Debug)]
pub struct NextGeneration {
    /// The spent token's row id.
    pub spent: Uuid,
    /// The grant.
    pub grant: Uuid,
    /// The new generation number.
    pub generation: i32,
    /// The new access token's `jti`.
    pub access_jti: Uuid,
    /// Its expiry.
    pub access_expires_at: Timestamp,
    /// The new refresh token's hash.
    pub refresh_hash: Secret<[u8; 32]>,
    /// Its expiry.
    pub refresh_expires_at: Timestamp,
}

/// Spends a refresh token and inserts the next generation, raising the grant's `expires_at`;
/// under the user lock, after [`refresh_token_for_update`].
pub async fn rotate(tx: &mut TenantTx<'_>, lock: &UserLock, next: &NextGeneration) -> Result<(), sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let spent = sqlx::query(
        "UPDATE identity.grant_token SET rotated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND rotated_at IS NULL",
    )
    .bind(tenant)
    .bind(next.spent)
    .execute(tx.conn())
    .await?;
    if spent.rows_affected() != 1 {
        return Err(sqlx::Error::Protocol("the refresh token was spent concurrently".into()));
    }
    insert_token(
        tx,
        next.grant,
        next.generation,
        next.access_jti,
        next.access_expires_at,
        Some((&next.refresh_hash, next.refresh_expires_at)),
    )
    .await?;
    let newest = next.refresh_expires_at.max(next.access_expires_at);
    sqlx::query(
        "UPDATE identity.grant SET expires_at = greatest(expires_at, to_timestamp($3::double precision / 1000000)), \
         updated_at = now(), last_used_at = now() WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant)
    .bind(next.grant)
    .bind(micros_f64(newest))
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Kn-dev spec p9/02 R21: rebinds the locked user's `grant` to `binding`, bound now. Under the
/// user lock, after [`refresh_token_for_update`].
pub async fn rebind(tx: &mut TenantTx<'_>, lock: &UserLock, grant: Uuid, binding: Bound) -> Result<(), sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "UPDATE identity.grant SET org_assignment_id = $4, org_node_id = $5, bound_at = now(), updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND user_id = $3 AND revoked_at IS NULL",
    )
    .bind(tenant)
    .bind(grant)
    .bind(lock.user())
    .bind(binding.assignment)
    .bind(binding.node)
    .execute(tx.conn())
    .await?;
    if done.rows_affected() != 1 {
        return Err(sqlx::Error::Protocol("the grant was revoked concurrently".into()));
    }
    Ok(())
}

/// The distinct assignments the locked user's live grants are bound to (kn-dev spec p9/02 R29:
/// the user rule reads each one's state).
pub async fn bound_assignments(tx: &mut TenantTx<'_>, lock: &UserLock) -> Result<Vec<Uuid>, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    sqlx::query_scalar(
        "SELECT DISTINCT org_assignment_id FROM identity.grant \
         WHERE tenant_id = $1 AND user_id = $2 AND revoked_at IS NULL ORDER BY 1",
    )
    .bind(tenant)
    .bind(lock.user())
    .fetch_all(tx.conn())
    .await
}

/// The users of `tx`'s tenant with a live grant bound at one of `nodes` (kn-dev spec p9/02 R30:
/// the node rule then revokes user by user, each under its lock).
pub async fn users_bound_at(tx: &mut TenantTx<'_>, nodes: &[Uuid]) -> Result<Vec<Uuid>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM identity.grant \
         WHERE tenant_id = $1 AND org_node_id = ANY($2) AND revoked_at IS NULL ORDER BY 1",
    )
    .bind(tenant)
    .bind(nodes)
    .fetch_all(tx.conn())
    .await
}

/// A later generation of a family, as the bound family's retry reads it (kn-dev spec p8/03 R9).
#[derive(Clone, Debug)]
pub struct Successor {
    /// The grant token's id.
    pub token_id: Uuid,
    /// Its generation.
    pub generation: i32,
    /// When it was presented, if it was.
    pub rotated_at: Option<Timestamp>,
    /// When a retry superseded it, if one did.
    pub superseded_at: Option<Timestamp>,
    /// When it was issued (database clock).
    pub created_at: Timestamp,
}

/// Every generation of `grant` after `generation`, oldest first, `FOR UPDATE`, and the
/// presented token's own `superseded_at`; under the user lock (kn-dev spec p8/03 R9).
pub async fn successors_for_update(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    grant: Uuid,
    generation: i32,
) -> Result<(Option<Timestamp>, Vec<Successor>), sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(
        "SELECT id, generation, \
         (extract(epoch FROM rotated_at) * 1000000)::bigint AS rotated_us, \
         (extract(epoch FROM superseded_at) * 1000000)::bigint AS superseded_us, \
         (extract(epoch FROM created_at) * 1000000)::bigint AS created_us \
         FROM identity.grant_token WHERE tenant_id = $1 AND grant_id = $2 AND generation >= $3 \
         ORDER BY generation FOR UPDATE",
    )
    .bind(tenant)
    .bind(grant)
    .bind(generation)
    .fetch_all(tx.conn())
    .await?;
    let mut presented = None;
    let mut later = Vec::new();
    for row in &rows {
        let found = Successor {
            token_id: row.try_get("id")?,
            generation: row.try_get("generation")?,
            rotated_at: ts(row.try_get("rotated_us")?),
            superseded_at: ts(row.try_get("superseded_us")?),
            created_at: ts(row.try_get("created_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
        };
        if found.generation == generation {
            presented = found.superseded_at;
        } else {
            later.push(found);
        }
    }
    Ok((presented, later))
}

/// Marks a never-presented successor superseded (kn-dev spec p8/03 R9): it is never accepted
/// again. [`rotate`] then spends it.
pub async fn supersede(tx: &mut TenantTx<'_>, lock: &UserLock, token_id: Uuid) -> Result<(), sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "UPDATE identity.grant_token SET superseded_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND rotated_at IS NULL AND superseded_at IS NULL",
    )
    .bind(tenant)
    .bind(token_id)
    .execute(tx.conn())
    .await?;
    if done.rows_affected() != 1 {
        return Err(sqlx::Error::Protocol("the successor was presented concurrently".into()));
    }
    Ok(())
}

/// The grant of an access token's `jti`, revoked or not (the revocation endpoint).
pub async fn grant_of_jti(tx: &mut TenantTx<'_>, jti: Uuid) -> Result<Option<GrantRow>, sqlx::Error> {
    const SQL: &str = "SELECT g.id AS grant_id, g.user_id, g.client_id, g.session_sid, g.scope, g.acr, g.amr, g.dpop_jkt, g.resource, \
         (extract(epoch FROM g.auth_time) * 1000000)::bigint AS auth_us, \
         (extract(epoch FROM g.refresh_expires_at) * 1000000)::bigint AS family_expires_us, \
         (extract(epoch FROM g.revoked_at) * 1000000)::bigint AS revoked_us, \
         (extract(epoch FROM g.created_at) * 1000000)::bigint AS created_us, \
         g.org_assignment_id, g.org_node_id, g.sign_in_method, g.sign_in_method_id, g.sign_in_method_node, \
         (extract(epoch FROM g.bound_at) * 1000000)::bigint AS bound_us \
         FROM identity.grant_token t JOIN identity.grant g ON g.tenant_id = t.tenant_id AND g.id = t.grant_id \
         WHERE t.tenant_id = $1 AND t.access_jti = $2";
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(SQL)
        .bind(tenant)
        .bind(jti)
        .fetch_optional(tx.conn())
        .await?;
    row.as_ref().map(grant_row).transpose()
}

/// What userinfo needs of an access token's grant: when it was created, if neither it nor the
/// token (kn-dev spec p9/02 R21: a switch revokes tokens by token) is revoked.
pub async fn live_grant_of_jti(tx: &mut TenantTx<'_>, jti: Uuid) -> Result<Option<Timestamp>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let micros: Option<i64> = sqlx::query_scalar(
        "SELECT (extract(epoch FROM g.created_at) * 1000000)::bigint FROM identity.grant_token t \
         JOIN identity.grant g ON g.tenant_id = t.tenant_id AND g.id = t.grant_id \
         WHERE t.tenant_id = $1 AND t.access_jti = $2 AND g.revoked_at IS NULL AND t.revoked_at IS NULL",
    )
    .bind(tenant)
    .bind(jti)
    .fetch_optional(tx.conn())
    .await?;
    Ok(ts(micros))
}

/// The live grant of an access token, as the password change reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveGrant {
    /// The grant id (the caller's grant, which a self-service change keeps).
    pub id: Uuid,
    /// Its client.
    pub client_id: String,
    /// When it was made (database clock).
    pub created_at: Timestamp,
}

/// The grant of an access token's `jti` whose user is `user`, if it is not revoked (spec p1/09b
/// → Password change: "a grant token with that `jti` for this tenant and `sub`").
pub async fn live_grant_of_access(
    tx: &mut TenantTx<'_>,
    jti: Uuid,
    user: Uuid,
) -> Result<Option<LiveGrant>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(
        "SELECT g.id, g.client_id, (extract(epoch FROM g.created_at) * 1000000)::bigint \
         FROM identity.grant_token t \
         JOIN identity.grant g ON g.tenant_id = t.tenant_id AND g.id = t.grant_id \
         WHERE t.tenant_id = $1 AND t.access_jti = $2 AND g.user_id = $3 AND g.revoked_at IS NULL",
    )
    .bind(tenant)
    .bind(jti)
    .bind(user)
    .fetch_optional(tx.conn())
    .await?;
    row.map(|row| {
        Ok(LiveGrant {
            id: row.try_get(0)?,
            client_id: row.try_get(1)?,
            created_at: ts(row.try_get(2)?).unwrap_or(Timestamp::UNIX_EPOCH),
        })
    })
    .transpose()
}

/// Whether `grant`, a grant of the locked user, is still not revoked, its row locked until the
/// transaction ends: the password change re-reads the caller's grant under the user lock, so a
/// revoke that committed after authentication answers `401` (spec p1/09b → Password change,
/// review finding 2).
pub async fn grant_is_live(tx: &mut TenantTx<'_>, lock: &UserLock, grant: Uuid) -> Result<bool, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let found: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM identity.grant \
         WHERE tenant_id = $1 AND id = $2 AND user_id = $3 AND revoked_at IS NULL FOR UPDATE",
    )
    .bind(tenant)
    .bind(grant)
    .bind(lock.user())
    .fetch_optional(tx.conn())
    .await?;
    Ok(found.is_some())
}

/// The live `kn-module-host` grant of a service principal (kn-dev spec p4/02 C21): its id and when
/// it was made, its row locked until the transaction ends. Under the user lock.
pub async fn live_service_grant(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
) -> Result<Option<(Uuid, Timestamp, Uuid)>, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let row: Option<(Uuid, i64, Uuid)> = sqlx::query_as(
        "SELECT id, (extract(epoch FROM created_at) * 1000000)::bigint, org_assignment_id FROM identity.grant \
         WHERE tenant_id = $1 AND user_id = $2 AND client_id = $3 AND actor_user_id IS NULL \
         AND revoked_at IS NULL ORDER BY created_at DESC LIMIT 1 FOR UPDATE",
    )
    .bind(tenant)
    .bind(lock.user())
    .bind(crate::clients::MODULE_HOST_CLIENT)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map(|(id, created, assignment)| (id, ts(Some(created)).unwrap_or(Timestamp::UNIX_EPOCH), assignment)))
}

/// Inserts a service principal's `kn-module-host` grant (no session, no code, scope `{}`), made at
/// `at` (the database clock under the user lock), whose tokens can be valid until `expires_at`, bound
/// to the principal's root assignment (kn-dev spec p9/02 R18).
pub async fn insert_service_grant(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    id: Uuid,
    at: Timestamp,
    expires_at: Timestamp,
    binding: Bound,
) -> Result<(), sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "INSERT INTO identity.grant (id, tenant_id, user_id, client_id, scope, auth_time, expires_at, \
         created_at, updated_at, grant_type, org_assignment_id, org_node_id, bound_at) \
         VALUES ($1, $2, $3, $4, '{}', to_timestamp($5::double precision / 1000000), \
         to_timestamp($6::double precision / 1000000), to_timestamp($5::double precision / 1000000), now(), \
         'jwt-bearer', $7, $8, to_timestamp($5::double precision / 1000000))",
    )
    .bind(id)
    .bind(tenant)
    .bind(lock.user())
    .bind(crate::clients::MODULE_HOST_CLIENT)
    .bind(micros_f64(at))
    .bind(micros_f64(expires_at))
    .bind(binding.assignment)
    .bind(binding.node)
    .execute(tx.conn())
    .await
    .map(drop)
}

/// One service token to record (kn-dev spec p4/02 C21).
#[derive(Debug)]
pub struct NewServiceToken {
    /// The principal's live `kn-module-host` grant.
    pub grant: Uuid,
    /// The token's `jti`.
    pub access_jti: Uuid,
    /// Its `exp`.
    pub access_expires_at: Timestamp,
    /// Its `iat`: the row's `created_at`.
    pub created_at: Timestamp,
    /// The grant request's `jti`.
    pub assertion_jti: Uuid,
}

/// Why a service token was not recorded.
#[derive(Debug, thiserror::Error)]
pub enum ServiceTokenInsertError {
    /// A grant request with this `jti` was redeemed before (`assertion_jti` is unique).
    #[error("the grant request was replayed")]
    Replayed,
    /// Any other database error.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// Records one service token under the user lock: the next generation of the grant, then the
/// grant's `expires_at` raised to the token's `exp`, so the sweeps and the revoke procedure find it.
pub async fn insert_service_token(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    token: &NewServiceToken,
) -> Result<(), ServiceTokenInsertError> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let inserted = sqlx::query(
        "INSERT INTO identity.grant_token (id, tenant_id, grant_id, generation, access_jti, access_expires_at, \
         assertion_jti, created_at) \
         SELECT $1, $2, $3, COALESCE(max(generation) + 1, 0), $4, to_timestamp($5::double precision / 1000000), \
         $6, to_timestamp($7::double precision / 1000000) \
         FROM identity.grant_token WHERE tenant_id = $2 AND grant_id = $3",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .bind(token.grant)
    .bind(token.access_jti)
    .bind(micros_f64(token.access_expires_at))
    .bind(token.assertion_jti)
    .bind(micros_f64(token.created_at))
    .execute(tx.conn())
    .await;
    match inserted {
        Ok(_) => {}
        Err(e) if is_unique_violation(&e, "grant_token_assertion_jti") => {
            return Err(ServiceTokenInsertError::Replayed);
        }
        Err(e) => return Err(e.into()),
    }
    sqlx::query(
        "UPDATE identity.grant SET expires_at = greatest(expires_at, to_timestamp($3::double precision / 1000000)), \
         updated_at = now() WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant)
    .bind(token.grant)
    .bind(micros_f64(token.access_expires_at))
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// An access token that may be a delegated token's source (kn-dev spec p5/01 C8 (11)), as its
/// grant token and grant hold it. Holds no token value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceToken {
    /// The grant.
    pub grant: Uuid,
    /// Its client.
    pub client_id: String,
    /// The grant's scope: the token's `scope`.
    pub scope: Vec<String>,
    /// The token's `exp`, Unix seconds (the claim's value).
    pub exp: i64,
    /// The grant is itself delegated (it has an actor).
    pub delegated: bool,
    /// The grant's resource: the token is a resource token (kn-dev spec p8/07 C21).
    pub resource: Option<String>,
    /// The grant's org assignment (kn-dev spec p9/02 R18).
    pub assignment: Uuid,
    /// When the grant was bound (R34).
    pub bound_at: Timestamp,
}

/// The access token `jti` of the locked user, if its grant is not revoked and the token has not
/// expired on the transaction's clock: a delegated token's access-token source (kn-dev spec p5/01
/// C8 (11)). Under the caller's user lock, so a revoke of the source waits for the mint, or the
/// mint sees it.
pub async fn live_source_token(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    jti: Uuid,
) -> Result<Option<SourceToken>, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(
        "SELECT g.id, g.client_id, g.scope, g.resource, g.actor_user_id IS NOT NULL AS delegated, \
         floor(extract(epoch FROM t.access_expires_at))::bigint AS exp, g.org_assignment_id, \
         (extract(epoch FROM g.bound_at) * 1000000)::bigint AS bound_us \
         FROM identity.grant_token t \
         JOIN identity.grant g ON g.tenant_id = t.tenant_id AND g.id = t.grant_id \
         WHERE t.tenant_id = $1 AND t.access_jti = $2 AND g.user_id = $3 AND g.revoked_at IS NULL \
         AND t.revoked_at IS NULL AND t.access_expires_at > now()",
    )
    .bind(tenant)
    .bind(jti)
    .bind(lock.user())
    .fetch_optional(tx.conn())
    .await?;
    row.map(|row| {
        Ok(SourceToken {
            grant: row.try_get("id")?,
            client_id: row.try_get("client_id")?,
            scope: row.try_get("scope")?,
            exp: row.try_get("exp")?,
            delegated: row.try_get("delegated")?,
            resource: row.try_get("resource")?,
            assignment: row.try_get("org_assignment_id")?,
            bound_at: ts(row.try_get("bound_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
        })
    })
    .transpose()
}

/// Which delegated grant: the caller (the lock's user), the acting principal and the source.
#[derive(Clone, Copy, Debug)]
pub struct Delegation<'a> {
    /// The install's service principal.
    pub actor: Uuid,
    /// `access-token` or `pat`.
    pub source_type: &'a str,
    /// The source token's `jti` or the PAT's id, as a lowercase hyphenated UUID.
    pub source_ref: &'a str,
}

/// The one live delegated grant of the locked caller, `delegation.actor` and the source (kn-dev
/// spec p5/01 C9): its id and when it was made, its row locked until the transaction ends.
pub async fn live_delegated_grant(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    delegation: Delegation<'_>,
) -> Result<Option<(Uuid, Timestamp, Uuid)>, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let row: Option<(Uuid, i64, Uuid)> = sqlx::query_as(
        "SELECT id, (extract(epoch FROM created_at) * 1000000)::bigint, org_assignment_id FROM identity.grant \
         WHERE tenant_id = $1 AND user_id = $2 AND actor_user_id = $3 AND source_type = $4 AND source_ref = $5 \
         AND revoked_at IS NULL FOR UPDATE",
    )
    .bind(tenant)
    .bind(lock.user())
    .bind(delegation.actor)
    .bind(delegation.source_type)
    .bind(delegation.source_ref)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map(|(id, created, assignment)| (id, ts(Some(created)).unwrap_or(Timestamp::UNIX_EPOCH), assignment)))
}

/// Inserts a delegated grant of the locked caller (client `kn-module-host`, no session, no code,
/// scope `{}`), made at `at`, whose tokens can be valid until `expires_at`, bound to the source's
/// assignment (kn-dev spec p9/02 R18).
pub async fn insert_delegated_grant(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    id: Uuid,
    delegation: Delegation<'_>,
    at: Timestamp,
    expires_at: Timestamp,
    binding: Bound,
) -> Result<(), sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "INSERT INTO identity.grant (id, tenant_id, user_id, client_id, scope, auth_time, expires_at, \
         created_at, updated_at, actor_user_id, source_type, source_ref, grant_type, org_assignment_id, \
         org_node_id, bound_at) \
         VALUES ($1, $2, $3, $4, '{}', to_timestamp($5::double precision / 1000000), \
         to_timestamp($6::double precision / 1000000), to_timestamp($5::double precision / 1000000), now(), \
         $7, $8, $9, 'jwt-bearer', $10, $11, to_timestamp($5::double precision / 1000000))",
    )
    .bind(id)
    .bind(tenant)
    .bind(lock.user())
    .bind(crate::clients::MODULE_HOST_CLIENT)
    .bind(micros_f64(at))
    .bind(micros_f64(expires_at))
    .bind(delegation.actor)
    .bind(delegation.source_type)
    .bind(delegation.source_ref)
    .bind(binding.assignment)
    .bind(binding.node)
    .execute(tx.conn())
    .await
    .map(drop)
}

/// What one tenant's `service token cleanup` deleted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServiceTokenCleanup {
    /// `grant_token` rows of `kn-module-host` grants expired more than the retention ago.
    pub tokens: u64,
    /// Revoked `kn-module-host` grants left without a token.
    pub grants: u64,
    /// `grant_token` rows of delegated grants expired more than their retention ago (kn-dev spec
    /// p5/01 C9).
    pub delegated_tokens: u64,
    /// Revoked delegated grants left without a token.
    pub delegated_grants: u64,
}

/// Deletes `tx`'s tenant's service-token rows that no check can need (kn-dev spec p4/02 C21): the
/// `grant_token` rows of `kn-module-host` grants whose `expires_at` is more than `retention` old,
/// then the revoked `kn-module-host` grants left without a token; the same for the delegated grants
/// (kn-dev spec p5/01 C9) with `delegated_retention`. No lock: no live token's row and no live
/// grant is touched, so the revoke procedure and the mint never miss one.
pub async fn delete_expired_service_tokens(
    tx: &mut TenantTx<'_>,
    retention: std::time::Duration,
    delegated_retention: std::time::Duration,
) -> Result<ServiceTokenCleanup, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let tokens = "DELETE FROM identity.grant_token t USING identity.grant g \
         WHERE t.tenant_id = $1 AND g.tenant_id = t.tenant_id AND g.id = t.grant_id AND g.client_id = $2 \
         AND (g.actor_user_id IS NOT NULL) = $4 \
         AND t.access_expires_at < now() - make_interval(secs => $3::double precision)";
    let grants = "DELETE FROM identity.grant g WHERE g.tenant_id = $1 AND g.client_id = $2 \
         AND (g.actor_user_id IS NOT NULL) = $3 AND g.revoked_at IS NOT NULL \
         AND NOT EXISTS (SELECT 1 FROM identity.grant_token t WHERE t.tenant_id = g.tenant_id AND t.grant_id = g.id)";
    let mut deleted = ServiceTokenCleanup::default();
    for (delegated, retention) in [(false, retention), (true, delegated_retention)] {
        let tokens = sqlx::query(tokens)
            .bind(tenant)
            .bind(crate::clients::MODULE_HOST_CLIENT)
            .bind(retention.as_secs_f64())
            .bind(delegated)
            .execute(tx.conn())
            .await?
            .rows_affected();
        let grants = sqlx::query(grants)
            .bind(tenant)
            .bind(crate::clients::MODULE_HOST_CLIENT)
            .bind(delegated)
            .execute(tx.conn())
            .await?
            .rows_affected();
        if delegated {
            deleted.delegated_tokens = tokens;
            deleted.delegated_grants = grants;
        } else {
            deleted.tokens = tokens;
            deleted.grants = grants;
        }
    }
    Ok(deleted)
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
