//! The SQL of connected apps (kn-dev spec p5/08): `identity.connected_app_secret` (C5) and the
//! app clients' grants (C10, C12, C20). Every statement runs in the tenant's `TenantTx` and names
//! its tenant; the grant writes take the user lock.

use jiff::Timestamp;
use kn_config::Secret;
use kn_db::TenantTx;
use sqlx::Row;
use uuid::Uuid;

use super::{UserLock, micros_f64, ts};

/// `hmac-sha256`: the HMAC of the secret under `KN_IDENTITY_HASH_KEY` (C5).
pub const SCHEME_HMAC: &str = "hmac-sha256";
/// `bcrypt`: a migrated verifier, replaced at its first good check (C8).
pub const SCHEME_BCRYPT: &str = "bcrypt";

/// One stored secret. The verifier is a [`Secret`]; nothing here serializes.
pub struct SecretRow {
    /// The secret's id.
    pub id: Uuid,
    /// Its app.
    pub app_id: Uuid,
    /// The app's `client_id`.
    pub client_id: String,
    /// 1 or 2.
    pub slot: i16,
    /// [`SCHEME_HMAC`] or [`SCHEME_BCRYPT`].
    pub scheme: String,
    /// The verifier.
    pub verifier: Secret<Vec<u8>>,
    /// The secret's last four characters; null on a migrated row.
    pub hint: Option<String>,
    /// When it was made.
    pub created_at: Timestamp,
    /// Who made it; null on a migrated row.
    pub created_by: Option<Uuid>,
    /// Its end; null only on a migrated row.
    pub expires_at: Option<Timestamp>,
    /// Its last good check, stamped at most hourly.
    pub last_used_at: Option<Timestamp>,
}

impl std::fmt::Debug for SecretRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretRow")
            .field("id", &self.id)
            .field("app_id", &self.app_id)
            .field("slot", &self.slot)
            .field("scheme", &self.scheme)
            .field("hint", &self.hint)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// The columns [`secret_row`] reads (a macro, so every statement stays one literal).
macro_rules! secret_columns {
    () => {
        "id, app_id, client_id, slot, scheme, verifier, hint, \
         (extract(epoch FROM created_at) * 1000000)::bigint AS created_us, created_by, \
         (extract(epoch FROM expires_at) * 1000000)::bigint AS expires_us, \
         (extract(epoch FROM last_used_at) * 1000000)::bigint AS used_us"
    };
}

fn secret_row(row: &sqlx::postgres::PgRow) -> Result<SecretRow, sqlx::Error> {
    let verifier: Vec<u8> = row.try_get("verifier")?;
    Ok(SecretRow {
        id: row.try_get("id")?,
        app_id: row.try_get("app_id")?,
        client_id: row.try_get("client_id")?,
        slot: row.try_get("slot")?,
        scheme: row.try_get("scheme")?,
        verifier: Secret::new(verifier),
        hint: row.try_get("hint")?,
        created_at: ts(row.try_get("created_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
        created_by: row.try_get("created_by")?,
        expires_at: ts(row.try_get("expires_us")?),
        last_used_at: ts(row.try_get("used_us")?),
    })
}

macro_rules! select_secrets {
    ($tail:literal) => {
        concat!(
            "SELECT ",
            secret_columns!(),
            " FROM identity.connected_app_secret WHERE tenant_id = $1 AND ",
            $tail
        )
    };
}

/// The app's secrets, oldest first (C7).
pub async fn secrets_of_app(tx: &mut TenantTx<'_>, app: Uuid) -> Result<Vec<SecretRow>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(select_secrets!("app_id = $2 ORDER BY created_at, id"))
        .bind(tenant)
        .bind(app)
        .fetch_all(tx.conn())
        .await?;
    rows.iter().map(secret_row).collect()
}

/// The secrets of `client_id`, slot order (C11's check reads both).
pub async fn secrets_of_client(tx: &mut TenantTx<'_>, client_id: &str) -> Result<Vec<SecretRow>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(select_secrets!("client_id = $2 ORDER BY slot"))
        .bind(tenant)
        .bind(client_id)
        .fetch_all(tx.conn())
        .await?;
    rows.iter().map(secret_row).collect()
}

/// One secret by id.
pub async fn secret(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<SecretRow>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(select_secrets!("id = $2"))
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    row.as_ref().map(secret_row).transpose()
}

/// A secret to store.
pub struct NewSecret<'a> {
    /// The id (UUIDv7).
    pub id: Uuid,
    /// The app.
    pub app_id: Uuid,
    /// The app's `client_id`.
    pub client_id: &'a str,
    /// The free slot.
    pub slot: i16,
    /// The HMAC.
    pub verifier: &'a Secret<[u8; 32]>,
    /// The last four characters.
    pub hint: &'a str,
    /// The caller.
    pub created_by: Uuid,
    /// The end.
    pub expires_at: Timestamp,
}

/// Why a secret insert failed.
#[derive(Debug, thiserror::Error)]
pub enum SecretInsertError {
    /// Another mint took the slot first (`UNIQUE (tenant_id, client_id, slot)`).
    #[error("the slot is taken")]
    SlotTaken,
    /// Any other database error.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// Stores a new HMAC secret; answers its `created_at`.
pub async fn insert_secret(tx: &mut TenantTx<'_>, secret: &NewSecret<'_>) -> Result<Timestamp, SecretInsertError> {
    let tenant = tx.tenant().as_uuid();
    let result = sqlx::query(
        "INSERT INTO identity.connected_app_secret (id, tenant_id, app_id, client_id, slot, scheme, verifier, hint, \
         created_by, expires_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, 'hmac-sha256', $6, $7, $8, to_timestamp($9::double precision / 1000000), now()) \
         RETURNING (extract(epoch FROM created_at) * 1000000)::bigint AS created_us",
    )
    .bind(secret.id)
    .bind(tenant)
    .bind(secret.app_id)
    .bind(secret.client_id)
    .bind(secret.slot)
    .bind(secret.verifier.expose().to_vec())
    .bind(secret.hint)
    .bind(secret.created_by)
    .bind(micros_f64(secret.expires_at))
    .fetch_one(tx.conn())
    .await;
    match result {
        Ok(row) => Ok(ts(row.try_get("created_us")?).unwrap_or(Timestamp::UNIX_EPOCH)),
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("23505") => Err(SecretInsertError::SlotTaken),
        Err(e) => Err(e.into()),
    }
}

/// Deletes one secret; answers it when it was there.
pub async fn delete_secret(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<SecretRow>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(concat!(
        "DELETE FROM identity.connected_app_secret WHERE tenant_id = $1 AND id = $2 RETURNING ",
        secret_columns!()
    ))
    .bind(tenant)
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(secret_row).transpose()
}

/// Deletes every secret of `app` (C10: the app is gone).
pub async fn delete_app_secrets(tx: &mut TenantTx<'_>, app: Uuid) -> Result<Vec<SecretRow>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(concat!(
        "DELETE FROM identity.connected_app_secret WHERE tenant_id = $1 AND app_id = $2 RETURNING ",
        secret_columns!()
    ))
    .bind(tenant)
    .bind(app)
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(secret_row).collect()
}

/// The apps that hold secrets and are not in `known`.
pub async fn secret_apps_not_in(tx: &mut TenantTx<'_>, known: &[Uuid]) -> Result<Vec<Uuid>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query_scalar(
        "SELECT DISTINCT app_id FROM identity.connected_app_secret WHERE tenant_id = $1 AND NOT (app_id = ANY($2)) \
         ORDER BY app_id",
    )
    .bind(tenant)
    .bind(known)
    .fetch_all(tx.conn())
    .await
}

/// C8: a migrated row becomes the HMAC of the secret it just verified. Only a row still `bcrypt`
/// changes, so two concurrent checks rehash once.
pub async fn rehash_secret(tx: &mut TenantTx<'_>, id: Uuid, verifier: &Secret<[u8; 32]>) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "UPDATE identity.connected_app_secret SET scheme = 'hmac-sha256', verifier = $3, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND scheme = 'bcrypt'",
    )
    .bind(tenant)
    .bind(id)
    .bind(verifier.expose().to_vec())
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() == 1)
}

/// C23: `last_used_at` after a good check, at most once an hour. Answers whether it wrote.
pub async fn stamp_used(tx: &mut TenantTx<'_>, id: Uuid) -> Result<bool, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "UPDATE identity.connected_app_secret SET last_used_at = now(), updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND (last_used_at IS NULL OR last_used_at < now() - interval '1 hour')",
    )
    .bind(tenant)
    .bind(id)
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() == 1)
}

/// One live grant of an app client, for the reconcile (C10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveAppGrant {
    /// The grant.
    pub id: Uuid,
    /// Its user.
    pub user_id: Uuid,
    /// The app's `client_id`.
    pub client_id: String,
    /// The granted scope.
    pub scope: Vec<String>,
    /// How it was issued.
    pub grant_type: String,
    /// It is a refresh family.
    pub refresh: bool,
}

/// The live (not revoked, not ended) grants of app clients after `after`, by id.
pub async fn live_app_grants(tx: &mut TenantTx<'_>, after: Uuid, limit: i64) -> Result<Vec<LiveAppGrant>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(
        "SELECT id, user_id, client_id, scope, grant_type, (refresh_expires_at IS NOT NULL) AS refresh \
         FROM identity.grant WHERE tenant_id = $1 AND client_id LIKE 'kca\\_%' AND revoked_at IS NULL \
         AND expires_at > now() AND id > $2 ORDER BY id LIMIT $3",
    )
    .bind(tenant)
    .bind(after)
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    rows.iter()
        .map(|row| {
            Ok(LiveAppGrant {
                id: row.try_get("id")?,
                user_id: row.try_get("user_id")?,
                client_id: row.try_get("client_id")?,
                scope: row.try_get("scope")?,
                grant_type: row.try_get("grant_type")?,
                refresh: row.try_get("refresh")?,
            })
        })
        .collect()
}

/// One grant of an app, as the grants routes show it (C20).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppGrantRow {
    /// The grant.
    pub id: Uuid,
    /// The app's `client_id`.
    pub client_id: String,
    /// Its user: the app principal or the person.
    pub user_id: Uuid,
    /// How it was issued.
    pub grant_type: String,
    /// The granted scope.
    pub scope: Vec<String>,
    /// When.
    pub created_at: Timestamp,
    /// The newest grant token's `created_at`.
    pub last_issued_at: Option<Timestamp>,
    /// When no token of it can be valid any more.
    pub expires_at: Timestamp,
    /// When revoked.
    pub revoked_at: Option<Timestamp>,
    /// Why.
    pub revoke_reason: Option<String>,
}

macro_rules! grant_columns {
    () => {
        "g.id, g.client_id, g.user_id, g.grant_type, g.scope, \
         (extract(epoch FROM g.created_at) * 1000000)::bigint AS created_us, \
         (SELECT (extract(epoch FROM max(t.created_at)) * 1000000)::bigint FROM identity.grant_token t \
          WHERE t.tenant_id = g.tenant_id AND t.grant_id = g.id) AS issued_us, \
         (extract(epoch FROM g.expires_at) * 1000000)::bigint AS expires_us, \
         (extract(epoch FROM g.revoked_at) * 1000000)::bigint AS revoked_us, g.revoke_reason"
    };
}

fn grant_row(row: &sqlx::postgres::PgRow) -> Result<AppGrantRow, sqlx::Error> {
    Ok(AppGrantRow {
        id: row.try_get("id")?,
        client_id: row.try_get("client_id")?,
        user_id: row.try_get("user_id")?,
        grant_type: row.try_get("grant_type")?,
        scope: row.try_get("scope")?,
        created_at: ts(row.try_get("created_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
        last_issued_at: ts(row.try_get("issued_us")?),
        expires_at: ts(row.try_get("expires_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
        revoked_at: ts(row.try_get("revoked_us")?),
        revoke_reason: row.try_get("revoke_reason")?,
    })
}

macro_rules! active {
    () => {
        " AND g.revoked_at IS NULL AND g.expires_at > now()"
    };
}

/// The keyset: rows strictly after the cursor `(created_at, id)` in the newest-first order. `$3`
/// is the cursor's `created_at` in microseconds since the epoch, `$4` its id; a `NULL` `$3` is
/// the first page.
macro_rules! after_cursor {
    () => {
        " AND ($3::bigint IS NULL OR (g.created_at, g.id) < \
         (timestamptz 'epoch' + $3::bigint * interval '1 microsecond', $4::uuid))"
    };
}

const GRANTS: &str = concat!(
    "SELECT ",
    grant_columns!(),
    " FROM identity.grant g WHERE g.tenant_id = $1 AND g.client_id = $2",
    after_cursor!(),
    " ORDER BY g.created_at DESC, g.id DESC LIMIT $5"
);
const ACTIVE_GRANTS: &str = concat!(
    "SELECT ",
    grant_columns!(),
    " FROM identity.grant g WHERE g.tenant_id = $1 AND g.client_id = $2",
    active!(),
    after_cursor!(),
    " ORDER BY g.created_at DESC, g.id DESC LIMIT $5"
);

/// A grants-list cursor: the last row's `created_at` (microseconds) and id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GrantCursor {
    /// `created_at`, microseconds since the epoch.
    pub created_us: i64,
    /// The grant's id.
    pub id: Uuid,
}

/// Up to `limit` of `client_id`'s grants after `after`, newest first (`created_at`, then id);
/// only live ones when `active`.
pub async fn app_grants(
    tx: &mut TenantTx<'_>,
    client_id: &str,
    active: bool,
    after: Option<GrantCursor>,
    limit: i64,
) -> Result<Vec<AppGrantRow>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(if active { ACTIVE_GRANTS } else { GRANTS })
        .bind(tenant)
        .bind(client_id)
        .bind(after.map(|c| c.created_us))
        .bind(after.map(|c| c.id))
        .bind(limit)
        .fetch_all(tx.conn())
        .await?;
    rows.iter().map(grant_row).collect()
}

/// One grant of an app client by id; `None` for any other grant.
pub async fn app_grant(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<AppGrantRow>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(concat!(
        "SELECT ",
        grant_columns!(),
        " FROM identity.grant g WHERE g.tenant_id = $1 AND g.id = $2 AND g.client_id LIKE 'kca\\_%'"
    ))
    .bind(tenant)
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(grant_row).transpose()
}

/// The principal's live machine grants of `client_id`, oldest first (C12's cap).
pub async fn live_machine_grants(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    client_id: &str,
) -> Result<Vec<Uuid>, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    sqlx::query_scalar(
        "SELECT id FROM identity.grant WHERE tenant_id = $1 AND user_id = $2 AND client_id = $3 \
         AND grant_type = 'client_credentials' AND revoked_at IS NULL AND expires_at > now() \
         ORDER BY created_at, id",
    )
    .bind(tenant)
    .bind(lock.user())
    .bind(client_id)
    .fetch_all(tx.conn())
    .await
}

/// One machine token to record (C12): its own grant and its one grant token.
#[derive(Debug)]
pub struct NewMachineGrant<'a> {
    /// The grant's id.
    pub id: Uuid,
    /// The app's `client_id`.
    pub client_id: &'a str,
    /// The granted scope.
    pub scope: &'a [String],
    /// `iat` (the database clock under the lock).
    pub at: Timestamp,
    /// The token's `exp`: the grant's end.
    pub expires_at: Timestamp,
    /// The token's `jti`.
    pub jti: Uuid,
    /// The app principal's root assignment (kn-dev spec p9/02 R18).
    pub binding: crate::assignments::Bound,
}

/// Inserts a machine grant (`grant_type` `client_credentials`, no session, no code) and its one
/// grant token, under the principal's lock.
pub async fn insert_machine_grant(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    grant: &NewMachineGrant<'_>,
) -> Result<(), sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "INSERT INTO identity.grant (id, tenant_id, user_id, client_id, scope, auth_time, expires_at, created_at, \
         updated_at, grant_type, org_assignment_id, org_node_id, bound_at) \
         VALUES ($1, $2, $3, $4, $5, to_timestamp($6::double precision / 1000000), \
         to_timestamp($7::double precision / 1000000), to_timestamp($6::double precision / 1000000), now(), \
         'client_credentials', $8, $9, to_timestamp($6::double precision / 1000000))",
    )
    .bind(grant.id)
    .bind(tenant)
    .bind(lock.user())
    .bind(grant.client_id)
    .bind(grant.scope)
    .bind(micros_f64(grant.at))
    .bind(micros_f64(grant.expires_at))
    .bind(grant.binding.assignment)
    .bind(grant.binding.node)
    .execute(tx.conn())
    .await?;
    sqlx::query(
        "INSERT INTO identity.grant_token (id, tenant_id, grant_id, generation, access_jti, access_expires_at, \
         created_at) VALUES ($1, $2, $3, 0, $4, to_timestamp($5::double precision / 1000000), \
         to_timestamp($6::double precision / 1000000))",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .bind(grant.id)
    .bind(grant.jti)
    .bind(micros_f64(grant.expires_at))
    .bind(micros_f64(grant.at))
    .execute(tx.conn())
    .await
    .map(drop)
}
