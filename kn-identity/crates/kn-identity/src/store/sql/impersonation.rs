//! The statements of staff impersonation (kn-dev spec p10/14 R39 to R54). An impersonation is one
//! `identity.grant` of the reserved client `kn-impersonation`: `user_id` the target, `actor_user_id`
//! the staff user, `source_grant_id` the staff user's own grant (migration 0070). Its one token's
//! `jti` is in `identity.grant_token`. Nothing here holds a token value.

use jiff::Timestamp;
use kn_db::TenantTx;
use sqlx::Row;
use uuid::Uuid;

use super::{UserLock, micros_f64, ts};
use crate::assignments::Bound;

/// The staff user's own grant, read under the staff user's lock (R39, R41).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActorSource {
    /// The grant.
    pub grant: Uuid,
    /// Its client.
    pub client_id: String,
    /// Its scope.
    pub scope: Vec<String>,
    /// Its sign-in time.
    pub auth_time: Timestamp,
    /// Its limit (`expires_at`: the family's end, never the access token's).
    pub expires_at: Timestamp,
    /// The access token's `exp`.
    pub token_expires_at: Timestamp,
    /// The assignment it is bound to.
    pub assignment: Uuid,
    /// When it was bound.
    pub bound_at: Timestamp,
    /// The grant is itself delegated or an impersonation (it has an actor).
    pub acting: bool,
}

/// The live grant of the staff user's access token `jti`, if neither it nor the token has ended on
/// the transaction's clock. Under the staff user's lock, so a revoke of it waits for the mint, or
/// the mint sees it.
pub async fn actor_source(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    jti: Uuid,
) -> Result<Option<ActorSource>, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(
        "SELECT g.id, g.client_id, g.scope, g.org_assignment_id, g.actor_user_id IS NOT NULL AS acting, \
         (extract(epoch FROM g.auth_time) * 1000000)::bigint AS auth_us, \
         (extract(epoch FROM g.expires_at) * 1000000)::bigint AS limit_us, \
         (extract(epoch FROM t.access_expires_at) * 1000000)::bigint AS token_us, \
         (extract(epoch FROM g.bound_at) * 1000000)::bigint AS bound_us \
         FROM identity.grant_token t \
         JOIN identity.grant g ON g.tenant_id = t.tenant_id AND g.id = t.grant_id \
         WHERE t.tenant_id = $1 AND t.access_jti = $2 AND g.user_id = $3 AND g.revoked_at IS NULL \
         AND t.revoked_at IS NULL AND t.access_expires_at > now() AND g.expires_at > now() FOR UPDATE OF g",
    )
    .bind(tenant)
    .bind(jti)
    .bind(lock.user())
    .fetch_optional(tx.conn())
    .await?;
    row.map(|row| {
        Ok(ActorSource {
            grant: row.try_get("id")?,
            client_id: row.try_get("client_id")?,
            scope: row.try_get("scope")?,
            auth_time: ts(row.try_get("auth_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
            expires_at: ts(row.try_get("limit_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
            token_expires_at: ts(row.try_get("token_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
            assignment: row.try_get("org_assignment_id")?,
            bound_at: ts(row.try_get("bound_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
            acting: row.try_get("acting")?,
        })
    })
    .transpose()
}

/// An impersonation grant as the lists and the sweeps read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Impersonation {
    /// The grant id.
    pub id: Uuid,
    /// The target.
    pub user_id: Uuid,
    /// The staff user.
    pub actor_user_id: Uuid,
    /// The staff user's own grant.
    pub source_grant_id: Uuid,
    /// `read-only` or `read-write`.
    pub mode: String,
    /// The stated reason.
    pub reason: String,
    /// The target's bound assignment.
    pub assignment: Uuid,
    /// The target's bound node.
    pub node: Uuid,
    /// When it was opened.
    pub created_at: Timestamp,
    /// When its token expires.
    pub expires_at: Timestamp,
    /// When it was revoked.
    pub revoked_at: Option<Timestamp>,
    /// Why (the grant's `revoke_reason`).
    pub revoke_reason: Option<String>,
    /// When its end was audited.
    pub audited_at: Option<Timestamp>,
    /// The staff user's own grant's assignment (the check's actor binding).
    pub source_assignment: Option<Uuid>,
    /// The staff user's own grant's node.
    pub source_node: Option<Uuid>,
    /// The staff user's own grant is live.
    pub source_live: bool,
}

fn impersonation(row: &sqlx::postgres::PgRow) -> Result<Impersonation, sqlx::Error> {
    Ok(Impersonation {
        id: row.try_get("id")?,
        user_id: row.try_get("user_id")?,
        actor_user_id: row.try_get("actor_user_id")?,
        source_grant_id: row.try_get("source_grant_id")?,
        mode: row.try_get("impersonation_mode")?,
        reason: row.try_get("impersonation_reason")?,
        assignment: row.try_get("org_assignment_id")?,
        node: row.try_get("org_node_id")?,
        created_at: ts(row.try_get("created_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
        expires_at: ts(row.try_get("expires_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
        revoked_at: ts(row.try_get("revoked_us")?),
        revoke_reason: row.try_get("revoke_reason")?,
        audited_at: ts(row.try_get("audited_us")?),
        source_assignment: row.try_get("source_assignment")?,
        source_node: row.try_get("source_node")?,
        source_live: row.try_get("source_live")?,
    })
}

/// The columns every read selects.
macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT id, user_id, actor_user_id, source_grant_id, impersonation_mode, impersonation_reason, \
             org_assignment_id, org_node_id, revoke_reason, \
             (extract(epoch FROM created_at) * 1000000)::bigint AS created_us, \
             (extract(epoch FROM expires_at) * 1000000)::bigint AS expires_us, \
             (extract(epoch FROM revoked_at) * 1000000)::bigint AS revoked_us, \
             (extract(epoch FROM impersonation_ended_audited_at) * 1000000)::bigint AS audited_us, \
             (SELECT s.org_assignment_id FROM identity.grant s \
              WHERE s.tenant_id = g.tenant_id AND s.id = g.source_grant_id) AS source_assignment, \
             (SELECT s.org_node_id FROM identity.grant s \
              WHERE s.tenant_id = g.tenant_id AND s.id = g.source_grant_id) AS source_node, \
             EXISTS (SELECT 1 FROM identity.grant s WHERE s.tenant_id = g.tenant_id AND s.id = g.source_grant_id \
              AND s.revoked_at IS NULL AND s.expires_at > now()) AS source_live \
             FROM identity.grant g WHERE tenant_id = $1 AND source_type = 'impersonation' ",
            $rest
        )
    };
}

/// The live impersonations of the locked staff user, oldest first, their rows locked (R43).
pub async fn live_of_actor(tx: &mut TenantTx<'_>, lock: &UserLock) -> Result<Vec<Impersonation>, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(select!(
        "AND actor_user_id = $2 AND revoked_at IS NULL AND expires_at > now() ORDER BY created_at, id FOR UPDATE"
    ))
    .bind(tenant)
    .bind(lock.user())
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(impersonation).collect()
}

/// One impersonation, live or not.
pub async fn by_id(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Impersonation>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(select!("AND id = $2"))
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    row.as_ref().map(impersonation).transpose()
}

/// The live impersonations of `actor`, newest first, at most `limit` (R42, R56).
pub async fn list_of_actor(tx: &mut TenantTx<'_>, actor: Uuid, limit: i64) -> Result<Vec<Impersonation>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(select!(
        "AND actor_user_id = $2 AND revoked_at IS NULL AND expires_at > now() ORDER BY created_at DESC, id DESC LIMIT $3"
    ))
    .bind(tenant)
    .bind(actor)
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(impersonation).collect()
}

/// The live impersonations of `user` as the target, newest first, at most `limit` (R42).
pub async fn list_of_target(tx: &mut TenantTx<'_>, user: Uuid, limit: i64) -> Result<Vec<Impersonation>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(select!(
        "AND user_id = $2 AND revoked_at IS NULL AND expires_at > now() ORDER BY created_at DESC, id DESC LIMIT $3"
    ))
    .bind(tenant)
    .bind(user)
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(impersonation).collect()
}

/// Every live impersonation of the tenant, oldest first, at most `limit`: the sweep's re-check
/// (R53).
pub async fn live(tx: &mut TenantTx<'_>, limit: i64) -> Result<Vec<Impersonation>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(select!(
        "AND revoked_at IS NULL AND expires_at > now() ORDER BY created_at, id LIMIT $2"
    ))
    .bind(tenant)
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(impersonation).collect()
}

/// The impersonations that have ended (revoked, or past `exp`) and whose `impersonation.ended` is
/// not written yet, at most `limit`.
pub async fn unaudited_ended(tx: &mut TenantTx<'_>, limit: i64) -> Result<Vec<Impersonation>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(select!(
        "AND impersonation_ended_audited_at IS NULL AND (revoked_at IS NOT NULL OR expires_at <= now()) \
         ORDER BY created_at, id LIMIT $2"
    ))
    .bind(tenant)
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(impersonation).collect()
}

/// Marks the end of `id` audited; `false` when another replica did first.
pub async fn mark_audited(tx: &mut TenantTx<'_>, id: Uuid) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "UPDATE identity.grant SET impersonation_ended_audited_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND source_type = 'impersonation' \
         AND impersonation_ended_audited_at IS NULL",
    )
    .bind(tenant)
    .bind(id)
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() == 1)
}

/// One impersonation to record.
#[derive(Clone, Copy, Debug)]
pub struct NewImpersonation<'a> {
    /// The grant id.
    pub id: Uuid,
    /// The staff user.
    pub actor: Uuid,
    /// The staff user's own grant.
    pub source_grant: Uuid,
    /// `read-only` or `read-write`.
    pub mode: &'a str,
    /// The stated reason.
    pub reason: &'a str,
    /// The target's binding.
    pub binding: Bound,
    /// When it is made (the database clock).
    pub at: Timestamp,
    /// When its token expires.
    pub expires_at: Timestamp,
}

/// Inserts the impersonation grant of the locked target (client `kn-impersonation`, no session, no
/// code, no refresh, scope `{}`), bound to the target's assignment (kn-dev spec p9/02 R18). The
/// staff user's lock is held too: the mint takes both.
pub async fn insert(tx: &mut TenantTx<'_>, target: &UserLock, new: &NewImpersonation<'_>) -> Result<(), sqlx::Error> {
    target.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "INSERT INTO identity.grant (id, tenant_id, user_id, client_id, scope, auth_time, expires_at, \
         created_at, updated_at, actor_user_id, source_type, source_ref, source_grant_id, grant_type, \
         org_assignment_id, org_node_id, bound_at, impersonation_mode, impersonation_reason) \
         VALUES ($1, $2, $3, $4, '{}', to_timestamp($5::double precision / 1000000), \
         to_timestamp($6::double precision / 1000000), to_timestamp($5::double precision / 1000000), now(), \
         $7, 'impersonation', $8, $9, 'jwt-bearer', $10, $11, to_timestamp($5::double precision / 1000000), \
         $12, $13)",
    )
    .bind(new.id)
    .bind(tenant)
    .bind(target.user())
    .bind(crate::clients::IMPERSONATION_CLIENT)
    .bind(micros_f64(new.at))
    .bind(micros_f64(new.expires_at))
    .bind(new.actor)
    .bind(new.source_grant.hyphenated().to_string())
    .bind(new.source_grant)
    .bind(new.binding.assignment)
    .bind(new.binding.node)
    .bind(new.mode)
    .bind(new.reason)
    .execute(tx.conn())
    .await
    .map(drop)
}
